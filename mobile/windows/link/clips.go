package link

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	clipsPage    = 50
	clipCacheMax = 2000
	medalPrefix  = "m."
)

var (
	videoTypes   = map[string]string{".mp4": "video/mp4", ".mkv": "video/x-matroska", ".webm": "video/webm", ".mov": "video/quicktime"}
	medalName    = regexp.MustCompile(`^MedalTV(.+?)\d{14,}`)
	genericNames = map[string]bool{"": true, "soundhandler": true, "audiohandler": true, "core media audio": true,
		"gpac isomedia handler": true}
)

type clipTrack struct {
	Codec    string  `json:"codec"`
	Channels int     `json:"channels"`
	Name     *string `json:"name"`
}

type clipMeta struct {
	Duration *float64    `json:"duration"`
	Width    int         `json:"width"`
	Height   int         `json:"height"`
	FPS      *float64    `json:"fps"`
	Codec    string      `json:"codec"`
	Tracks   []clipTrack `json:"tracks"`
}

type clipFile struct {
	rel   string
	path  string
	game  *string
	size  int64
	mtime time.Time
}

func (c clipFile) key() string {
	return fmt.Sprintf("m:%s|%d|%d", c.rel, c.mtime.UnixNano(), c.size)
}

func clipID(rel string) string {
	return medalPrefix + base64.RawURLEncoding.EncodeToString([]byte(rel))
}

type Clips struct {
	Medal  func() string
	Media  *Media
	Thumbs *Thumbs
	Cache  string

	mu          sync.Mutex
	cache       map[string]clipMeta
	order       []string
	dirty       bool
	prefetching bool
	exports     chan struct{}
}

func NewClips(medal func() string, media *Media, thumbs *Thumbs, cache string) *Clips {
	return &Clips{Medal: medal, Media: media, Thumbs: thumbs, Cache: cache, exports: make(chan struct{}, 2)}
}

func medalGame(rel string) *string {
	parts := strings.Split(rel, "/")
	if parts[0] == "Clips" && len(parts) == 3 {
		return &parts[1]
	}
	if m := medalName.FindStringSubmatch(parts[len(parts)-1]); m != nil {
		return &m[1]
	}
	return nil
}

func isVideo(name string) bool {
	_, ok := videoTypes[strings.ToLower(filepath.Ext(name))]
	return ok
}

func (c *Clips) folder() string {
	if c.Medal == nil {
		return ""
	}
	return c.Medal()
}

func (c *Clips) scan() []clipFile {
	base := c.folder()
	found := []clipFile{}
	if base == "" {
		return found
	}
	add := func(rel string, info os.FileInfo) {
		found = append(found, clipFile{rel: rel, path: filepath.Join(base, filepath.FromSlash(rel)),
			game: medalGame(rel), size: info.Size(), mtime: info.ModTime()})
	}
	for _, sub := range []string{"Clips", "Edits"} {
		entries, err := os.ReadDir(filepath.Join(base, sub))
		if err != nil {
			continue
		}
		for _, e := range entries {
			info, err := e.Info()
			if err != nil || isLink(info) {
				continue
			}
			if sub == "Clips" && info.IsDir() {
				files, err := os.ReadDir(filepath.Join(base, sub, e.Name()))
				if err != nil {
					continue
				}
				for _, file := range files {
					fi, err := file.Info()
					if err == nil && fi.Mode().IsRegular() && isVideo(file.Name()) {
						add(sub+"/"+e.Name()+"/"+file.Name(), fi)
					}
				}
			} else if info.Mode().IsRegular() && isVideo(e.Name()) {
				add(sub+"/"+e.Name(), info)
			}
		}
	}
	sort.SliceStable(found, func(i, j int) bool { return found[i].mtime.After(found[j].mtime) })
	return found
}

var clipNotFound = Fail(404, "not_found", "Clip not found.")

func (c *Clips) resolve(id string) (clipFile, error) {
	if !strings.HasPrefix(id, medalPrefix) {
		return clipFile{}, Fail(404, "linux_only",
			"This clip was recorded on Linux and lives in its home folder. With the PC on Windows, only Medal clips show up.")
	}
	raw, err := base64.RawURLEncoding.DecodeString(strings.TrimRight(id[len(medalPrefix):], "="))
	if err != nil {
		return clipFile{}, clipNotFound
	}
	rel := string(raw)
	parts := strings.Split(rel, "/")
	if rel == "" || len(parts) > 3 || (parts[0] != "Clips" && parts[0] != "Edits") || strings.ContainsAny(rel, "\x00\\:") {
		return clipFile{}, clipNotFound
	}
	for _, p := range parts {
		if p == "" || p == "." || p == ".." {
			return clipFile{}, clipNotFound
		}
	}
	base := c.folder()
	if base == "" || !isVideo(rel) {
		return clipFile{}, clipNotFound
	}
	path := filepath.Join(base, filepath.FromSlash(rel))
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() || !within(base, path) {
		return clipFile{}, clipNotFound
	}
	return clipFile{rel: rel, path: path, game: medalGame(rel), size: info.Size(), mtime: info.ModTime()}, nil
}

func (c *Clips) loadCache() {
	if c.cache != nil {
		return
	}
	c.cache = map[string]clipMeta{}
	if raw, err := os.ReadFile(c.Cache); err == nil {
		var saved struct {
			Order []string            `json:"order"`
			Items map[string]clipMeta `json:"items"`
		}
		if json.Unmarshal(raw, &saved) == nil && saved.Items != nil {
			c.cache, c.order = saved.Items, saved.Order
		}
	}
}

func (c *Clips) saveCache() {
	c.mu.Lock()
	if !c.dirty || c.cache == nil || c.Cache == "" {
		c.mu.Unlock()
		return
	}
	for len(c.order) > clipCacheMax {
		delete(c.cache, c.order[0])
		c.order = c.order[1:]
	}
	data, err := json.Marshal(map[string]any{"order": c.order, "items": c.cache})
	c.dirty = false
	c.mu.Unlock()
	if err != nil {
		return
	}
	os.MkdirAll(filepath.Dir(c.Cache), 0o755)
	tmp := c.Cache + ".tmp"
	if os.WriteFile(tmp, data, 0o644) == nil {
		os.Rename(tmp, c.Cache)
	}
}

func (c *Clips) probe(clip clipFile) *clipMeta {
	c.mu.Lock()
	c.loadCache()
	if m, ok := c.cache[clip.key()]; ok {
		c.mu.Unlock()
		return &m
	}
	c.mu.Unlock()
	p, ok := c.Media.probe(clip.path)
	if !ok {
		return nil
	}
	meta := clipMeta{Duration: p.duration(), Tracks: []clipTrack{}}
	videoDone := false
	for _, s := range p.Streams {
		switch s.CodecType {
		case "video":
			if videoDone {
				continue
			}
			videoDone = true
			meta.Width, meta.Height, meta.Codec = s.Width, s.Height, s.CodecName
			if num, den, ok := strings.Cut(s.Rate, "/"); ok {
				n, e1 := strconv.ParseFloat(num, 64)
				d, e2 := strconv.ParseFloat(den, 64)
				if e1 == nil && e2 == nil && d > 0 {
					fps := float64(int(n/d*100+0.5)) / 100
					meta.FPS = &fps
				}
			}
		case "audio":
			t := clipTrack{Codec: s.CodecName, Channels: s.Channels}
			name := strings.TrimSpace(s.Tags["title"])
			if name == "" {
				name = strings.TrimSpace(s.Tags["handler_name"])
			}
			if !genericNames[strings.ToLower(name)] {
				if r := []rune(name); len(r) > 40 {
					name = string(r[:40])
				}
				t.Name = &name
			}
			meta.Tracks = append(meta.Tracks, t)
		}
	}
	c.mu.Lock()
	if _, ok := c.cache[clip.key()]; !ok {
		c.order = append(c.order, clip.key())
	}
	c.cache[clip.key()] = meta
	c.dirty = true
	c.mu.Unlock()
	return &meta
}

func (c *Clips) cached(clip clipFile) bool {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.loadCache()
	_, ok := c.cache[clip.key()]
	return ok
}

func tracksView(meta *clipMeta) []map[string]any {
	out := []map[string]any{}
	for i, t := range meta.Tracks {
		label := fmt.Sprintf("Track %d", i+1)
		switch {
		case t.Name != nil:
			label = *t.Name
		case len(meta.Tracks) == 1:
			label = "Audio"
		}
		out = append(out, map[string]any{"index": i + 1, "label": label, "codec": nullable(t.Codec), "channels": t.Channels})
	}
	return out
}

func (c *Clips) item(clip clipFile, meta *clipMeta) map[string]any {
	var duration any
	if meta != nil && meta.Duration != nil {
		duration = *meta.Duration
	}
	var game any
	if clip.game != nil {
		game = *clip.game
	}
	return map[string]any{"id": clipID(clip.rel), "game": game, "name": filepath.Base(clip.path), "size": clip.size,
		"time": isoTime(clip.mtime), "duration": duration, "source": "medal"}
}

func (s *Server) AddClips(c *Clips) {
	editor := func(*call) (any, error) {
		return nil, Fail(404, "linux_only", "The clip editor lives on Linux. The PC is on Windows right now.")
	}
	readOnly := func(*call) (any, error) {
		return nil, Fail(403, "read_only", "Medal clips are deleted from Medal itself.")
	}
	s.add("GET", "/v1/clips", "files.read", false, func(cl *call) (any, error) { return c.list(cl.req.URL.Query()) })
	s.add("GET", "/v1/clips/games", "files.read", false, func(*call) (any, error) { return c.games(), nil })
	s.add("GET", "/v1/clips/{id}", "files.read", false, func(cl *call) (any, error) { return c.meta(cl.params["id"]) })
	s.add("GET", "/v1/clips/{id}/thumb", "files.read", false, func(cl *call) (any, error) {
		return c.thumb(cl.params["id"], thumbSize(cl.req.URL.Query().Get("size")))
	})
	s.add("GET", "/v1/clips/{id}/stream", "files.read", false, func(cl *call) (any, error) { return c.stream(cl.params["id"]) })
	s.add("GET", "/v1/clips/{id}/export", "files.read", false, func(cl *call) (any, error) {
		q := cl.req.URL.Query()
		return c.export(cl.params["id"], q.Get("tracks"), q.Get("download") == "1")
	})
	s.add("POST", "/v1/clips/{id}/trash", "files.write", true, readOnly)
	s.add("POST", "/v1/clips/{id}/delete/prepare", "files.write", false, readOnly)
	s.add("POST", "/v1/clips/{id}/delete/execute", "files.write", true, readOnly)
	s.add("GET", "/v1/clips/{id}/frames", "files.read", false, editor)
	s.add("POST", "/v1/clips/{id}/edit", "files.write", true, editor)

	s.add("GET", "/v1/edits", "files.read", false, func(*call) (any, error) { return map[string]any{"items": []any{}}, nil })
	s.add("GET", "/v1/edits/{id}", "files.read", false, editor)
	s.add("POST", "/v1/edits/{id}/cancel", "files.write", true, editor)
}

func parseDay(v, name string) (*time.Time, error) {
	if v == "" {
		return nil, nil
	}
	for _, layout := range []string{time.RFC3339, "2006-01-02T15:04:05", "2006-01-02T15:04", "2006-01-02"} {
		var t time.Time
		var err error
		if layout == time.RFC3339 {
			t, err = time.Parse(layout, v)
		} else {
			t, err = time.ParseInLocation(layout, v, time.Local)
		}
		if err == nil {
			return &t, nil
		}
	}
	return nil, Fail(400, "bad_request", "Invalid date in "+name+".")
}

func parseNumber(v, name string) (*float64, error) {
	if v == "" {
		return nil, nil
	}
	f, err := strconv.ParseFloat(v, 64)
	if err != nil {
		return nil, Fail(400, "bad_request", "Invalid number in "+name+".")
	}
	return &f, nil
}

func (c *Clips) probeAll(clips []clipFile, workers int) map[string]*clipMeta {
	out := make(map[string]*clipMeta, len(clips))
	var mu sync.Mutex
	jobs := make(chan clipFile)
	var wg sync.WaitGroup
	for i := 0; i < workers; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for clip := range jobs {
				m := c.probe(clip)
				mu.Lock()
				out[clip.key()] = m
				mu.Unlock()
			}
		}()
	}
	for _, clip := range clips {
		jobs <- clip
	}
	close(jobs)
	wg.Wait()
	return out
}

func (c *Clips) list(q url.Values) (any, error) {
	clips := c.scan()
	game := q.Get("game")
	start, err := parseDay(q.Get("from"), "from")
	if err != nil {
		return nil, err
	}
	end, err := parseDay(q.Get("to"), "to")
	if err != nil {
		return nil, err
	}
	minS, err := parseNumber(q.Get("min_s"), "min_s")
	if err != nil {
		return nil, err
	}
	maxS, err := parseNumber(q.Get("max_s"), "max_s")
	if err != nil {
		return nil, err
	}
	filtered := clips[:0]
	for _, clip := range clips {
		if (game == "" || (clip.game != nil && *clip.game == game)) &&
			(start == nil || !clip.mtime.Before(*start)) && (end == nil || clip.mtime.Before(*end)) {
			filtered = append(filtered, clip)
		}
	}
	clips = filtered
	offset := 0
	if v := q.Get("cursor"); v != "" {
		if offset, err = strconv.Atoi(v); err != nil || offset < 0 {
			return nil, Fail(400, "bad_request", "Invalid cursor.")
		}
	}
	if minS != nil && maxS != nil && *minS > *maxS {
		return nil, Fail(400, "bad_request", "The minimum duration is above the maximum.")
	}
	needAll := minS != nil || maxS != nil
	page := func(list []clipFile) []clipFile {
		return list[min(offset, len(list)):min(offset+clipsPage, len(list))]
	}

	window := page(clips)
	if needAll {
		window = clips
	}
	metas := c.probeAll(window, 4)
	if needAll {
		kept := []clipFile{}
		for _, clip := range clips {
			m := metas[clip.key()]
			if m == nil || m.Duration == nil {
				continue
			}
			if (minS == nil || *m.Duration >= *minS) && (maxS == nil || *m.Duration <= *maxS) {
				kept = append(kept, clip)
			}
		}
		clips = kept
		window = page(clips)
	}
	c.saveCache()
	if !needAll {
		c.prefetch(clips)
	}
	items := []map[string]any{}
	for _, clip := range window {
		items = append(items, c.item(clip, metas[clip.key()]))
	}
	var cursor any
	if offset+clipsPage < len(clips) {
		cursor = strconv.Itoa(offset + clipsPage)
	}
	return map[string]any{"items": items, "total": len(clips), "cursor": cursor}, nil
}

func (c *Clips) prefetch(clips []clipFile) {
	var pending []clipFile
	for _, clip := range clips {
		if !c.cached(clip) {
			pending = append(pending, clip)
		}
	}
	c.mu.Lock()
	if len(pending) == 0 || c.prefetching {
		c.mu.Unlock()
		return
	}
	c.prefetching = true
	c.mu.Unlock()
	go func() {
		defer func() {
			c.mu.Lock()
			c.prefetching = false
			c.mu.Unlock()
		}()
		for i := 0; i < len(pending); i += 10 {
			c.probeAll(pending[i:min(i+10, len(pending))], 2)
			c.saveCache()
		}
	}()
}

func (c *Clips) games() []map[string]any {
	type entry struct {
		game   any
		count  int
		size   int64
		latest time.Time
	}
	byGame := map[string]*entry{}
	var order []string
	for _, clip := range c.scan() {
		key, game := "\x00", any(nil)
		if clip.game != nil {
			key, game = *clip.game, *clip.game
		}
		e, ok := byGame[key]
		if !ok {
			e = &entry{game: game, latest: clip.mtime}
			byGame[key] = e
			order = append(order, key)
		}
		e.count++
		e.size += clip.size
	}
	out := []map[string]any{}
	for _, k := range order {
		e := byGame[k]
		out = append(out, map[string]any{"game": e.game, "count": e.count, "size": e.size, "latest": isoTime(e.latest)})
	}
	return out
}

func (c *Clips) meta(id string) (any, error) {
	clip, err := c.resolve(id)
	if err != nil {
		return nil, err
	}
	meta := c.probe(clip)
	c.saveCache()
	if meta == nil {
		if _, ffprobe := c.Media.tools(); ffprobe == "" {
			return nil, Fail(503, "unavailable", "No ffprobe on Windows to read the clips. Install ffmpeg or Medal.")
		}
		return nil, Fail(422, "unreadable", "ffprobe could not read this clip.")
	}
	out := c.item(clip, meta)
	out["width"], out["height"], out["fps"], out["codec"] = nil, nil, nil, nullable(meta.Codec)
	if meta.Width > 0 {
		out["width"], out["height"] = meta.Width, meta.Height
	}
	if meta.FPS != nil {
		out["fps"] = *meta.FPS
	}
	out["tracks"], out["deletable"], out["editable"] = tracksView(meta), false, false
	return out, nil
}

func (c *Clips) thumb(id string, size int) (any, error) {
	clip, err := c.resolve(id)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(clip.path)
	if err != nil || c.Thumbs == nil {
		return nil, Fail(404, "no_thumbnail", "No thumbnail for this clip.")
	}
	data, ok := c.Thumbs.Get(clip.path, info, videoTypes[strings.ToLower(filepath.Ext(clip.path))], size)
	if !ok {
		return nil, Fail(404, "no_thumbnail", "No thumbnail for this clip.")
	}
	return pngReply(data), nil
}

func (c *Clips) stream(id string) (any, error) {
	clip, err := c.resolve(id)
	if err != nil {
		return nil, err
	}
	file, info, err := openRegular(clip.path)
	if err != nil {
		return nil, clipNotFound
	}
	return fileReply(file, info, videoTypes[strings.ToLower(filepath.Ext(clip.path))], nil), nil
}

func (c *Clips) export(id, tracksParam string, download bool) (any, error) {
	clip, err := c.resolve(id)
	if err != nil {
		return nil, err
	}
	ffmpeg, _ := c.Media.tools()
	if ffmpeg == "" {
		return nil, Fail(503, "unavailable", "No ffmpeg on Windows to export. Download the original clip.")
	}
	meta := c.probe(clip)
	c.saveCache()
	if meta == nil {
		return nil, Fail(422, "unreadable", "ffprobe could not read this clip.")
	}
	count := len(meta.Tracks)
	var tracks []int
	seen := map[int]bool{}
	for _, part := range strings.Split(tracksParam, ",") {
		if part = strings.TrimSpace(part); part == "" {
			continue
		}
		n, err := strconv.Atoi(part)
		if err != nil {
			return nil, Fail(400, "bad_request", "Invalid tracks: send comma-separated numbers.")
		}
		if !seen[n] {
			seen[n] = true
			tracks = append(tracks, n)
		}
	}
	sort.Ints(tracks)
	if count == 0 && len(tracks) > 0 {
		return nil, Fail(400, "bad_request", "This clip has no audio.")
	}
	if count > 0 && (len(tracks) == 0 || tracks[0] < 1 || tracks[len(tracks)-1] > count) {
		return nil, Fail(400, "bad_request", fmt.Sprintf("Pick tracks between 1 and %d.", count))
	}
	argv := []string{"-v", "error", "-nostdin", "-i", clip.path, "-map", "0:v:0"}
	switch len(tracks) {
	case 0:
		argv = append(argv, "-c", "copy")
	case 1:
		argv = append(argv, "-map", fmt.Sprintf("0:a:%d", tracks[0]-1), "-c", "copy")
	default:
		inputs := ""
		for _, t := range tracks {
			inputs += fmt.Sprintf("[0:a:%d]", t-1)
		}
		argv = append(argv, "-filter_complex", fmt.Sprintf("%samix=inputs=%d:normalize=0:duration=first[mix]", inputs, len(tracks)),
			"-map", "[mix]", "-c:v", "copy", "-c:a", "libopus", "-b:a", "192k")
	}
	if meta.Codec == "hevc" {
		argv = append(argv, "-tag:v", "hvc1")
	}
	argv = append(argv, "-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1")
	select {
	case c.exports <- struct{}{}:
	default:
		e := Fail(429, "busy", "Two exports are already running. Try again shortly.")
		e.Header = map[string]string{"Retry-After": "5"}
		return nil, e
	}
	name := filepath.Base(clip.path)
	return rawReply(func(w http.ResponseWriter, r *http.Request) {
		defer func() { <-c.exports }()
		ctx, cancel := context.WithCancel(r.Context())
		defer cancel()
		cmd := c.Media.command(ctx, ffmpeg, argv...)
		out, err := cmd.StdoutPipe()
		if err == nil {
			err = cmd.Start()
		}
		if err != nil {
			writeJSON(w, 500, map[string]string{"error": "internal", "message": "Could not start ffmpeg."})
			return
		}
		w.Header().Set("Content-Type", "video/mp4")
		w.Header().Set("Cache-Control", "no-store")
		if download {
			label := "no audio"
			if len(tracks) > 0 {
				parts := make([]string, len(tracks))
				for i, t := range tracks {
					parts[i] = strconv.Itoa(t)
				}
				label = strings.Join(parts, "+")
			}
			stem := strings.TrimSuffix(name, filepath.Ext(name))
			w.Header().Set("Content-Disposition", "attachment; filename*=UTF-8''"+rfc5987(fmt.Sprintf("%s (%s).mp4", stem, label)))
		}
		w.WriteHeader(http.StatusOK)
		flusher, _ := w.(http.Flusher)
		buf := make([]byte, 64<<10)
		for {
			n, rerr := out.Read(buf)
			if n > 0 {
				if _, werr := w.Write(buf[:n]); werr != nil {
					break
				}
				if flusher != nil {
					flusher.Flush()
				}
			}
			if rerr != nil {
				if rerr != io.EOF {
					Log.Warn("export of " + name + ": " + rerr.Error())
				}
				break
			}
		}
		cancel()
		cmd.Wait()
	}), nil
}
