package link

import (
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"mime"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

const (
	filesPage     = 200
	searchMax     = 500
	searchTime    = 3 * time.Second
	searchDepth   = 3
	partPrefix    = ".featheryone-upload-"
	partMaxAge    = 24 * time.Hour
	taskKeep      = 10 * time.Minute
	transferLimit = 500
)

var (
	uploadID     = regexp.MustCompile(`^[A-Za-z0-9_-]{16,64}$`)
	contentRange = regexp.MustCompile(`^bytes (?:(\d+)-(\d+)|\*)/(\d+)$`)
	foldPaths    = runtime.GOOS == "windows"
)

type Root struct {
	ID       string
	Label    string
	Path     string
	Writable bool
}

type RecentEntry struct {
	Path string
	When time.Time
}

type Blocklist struct {
	Dirs  []string
	Names []string
}

func (b *Blocklist) Has(path string) bool {
	if b == nil {
		return false
	}
	for _, d := range b.Dirs {
		if within(d, path) {
			return true
		}
	}
	name := strings.ToLower(filepath.Base(path))
	for _, p := range b.Names {
		if ok, _ := filepath.Match(p, name); ok {
			return true
		}
	}
	return false
}

type FS struct {
	Roots   func() []Root
	Space   func(path string) (free, total uint64, ok bool)
	Hidden  func(path string, info fs.FileInfo) bool
	Real    func(path string) (string, error)
	Blocked func() *Blocklist
	Trash   func(paths []string) []error
	Recent  func() []RecentEntry
}

type Files struct {
	FS
	Thumbs *Thumbs
	Media  *Media
	Now    func() time.Time

	mu      sync.Mutex
	tasks   map[string]*task
	uploads map[string]bool
}

func pathKey(p string) string {
	p = filepath.Clean(p)
	if foldPaths {
		p = strings.ToLower(p)
	}
	return p
}

func within(root, p string) bool {
	r, q := pathKey(root), pathKey(p)
	if q == r {
		return true
	}
	return strings.HasPrefix(q, strings.TrimRight(r, `\/`)+string(filepath.Separator))
}

func (f *Files) now() time.Time {
	if f.Now != nil {
		return f.Now()
	}
	return time.Now()
}

func (f *Files) real(p string) (string, error) {
	if f.Real != nil {
		return f.Real(p)
	}
	r, err := filepath.EvalSymlinks(p)
	if err != nil {
		return "", err
	}
	return filepath.Abs(r)
}

func (f *Files) blocked(p string) bool {
	if f.Blocked == nil {
		return false
	}
	return f.Blocked().Has(p)
}

func (f *Files) hidden(p string, info fs.FileInfo) bool {
	if strings.HasPrefix(info.Name(), ".") {
		return true
	}
	return f.Hidden != nil && f.Hidden(p, info)
}

func (f *Files) roots() []Root {
	var out []Root
	for _, r := range f.Roots() {
		if real, err := f.real(r.Path); err == nil {
			r.Path = real
		}
		out = append(out, r)
	}
	return out
}

func (f *Files) root(id string) (Root, error) {
	for _, r := range f.roots() {
		if r.ID == id {
			return r, nil
		}
	}
	return Root{}, Fail(404, "not_found", "Root does not exist or is unmounted.")
}

func validRel(rel string) bool {
	if rel == "" {
		return true
	}
	if strings.ContainsAny(rel, "\x00\\:") || strings.HasPrefix(rel, "/") {
		return false
	}
	for _, part := range strings.Split(strings.TrimSuffix(rel, "/"), "/") {

		if part == "" || part == "." || part == ".." || strings.HasSuffix(part, ".") || strings.HasSuffix(part, " ") {
			return false
		}
	}
	return true
}

func lexists(p string) bool {
	_, err := os.Lstat(p)
	return err == nil
}

var forbiddenPath = Fail(403, "forbidden", "Path outside the allowed folder.")

func (f *Files) resolve(rid, rel string, write, mustExist bool) (Root, string, error) {
	if rid == "" {
		rid = "home"
	}
	root, err := f.root(rid)
	if err != nil {
		return root, "", err
	}
	if write && !root.Writable {
		return root, "", Fail(403, "read_only", root.Label+" is read-only in the app.")
	}
	if !validRel(rel) {
		return root, "", forbiddenPath
	}
	joined := filepath.Join(root.Path, filepath.FromSlash(rel))
	real, err := f.real(joined)
	missing := false
	if err != nil {
		if lexists(joined) {
			return root, "", Fail(403, "forbidden", "No permission to open this.")
		}

		missing = true
		ancestor, rest := joined, ""
		for {
			parent := filepath.Dir(ancestor)
			if parent == ancestor {
				return root, "", Fail(404, "not_found", "Not found.")
			}
			rest = filepath.Join(filepath.Base(ancestor), rest)
			ancestor = parent
			if base, err := f.real(ancestor); err == nil {
				real = filepath.Join(base, rest)
				break
			}
		}
	}
	if !within(root.Path, real) {
		return root, "", forbiddenPath
	}
	if f.blocked(real) {
		return root, "", Fail(403, "forbidden", "This folder is blocked in the app.")
	}
	if missing && mustExist {
		return root, "", Fail(404, "not_found", "Not found.")
	}
	return root, real, nil
}

func relOf(root Root, real string) string {
	if pathKey(real) == pathKey(root.Path) {
		return ""
	}
	rel, err := filepath.Rel(root.Path, real)
	if err != nil {
		return ""
	}
	return filepath.ToSlash(rel)
}

var mimeTable = map[string]string{
	".mp4": "video/mp4", ".m4v": "video/x-m4v", ".mkv": "video/x-matroska", ".webm": "video/webm",
	".mov": "video/quicktime", ".avi": "video/x-msvideo", ".wmv": "video/x-ms-wmv", ".ts": "video/mp2t",
	".mp3": "audio/mpeg", ".flac": "audio/flac", ".ogg": "audio/ogg", ".opus": "audio/ogg", ".wav": "audio/x-wav",
	".m4a": "audio/mp4", ".aac": "audio/aac", ".wma": "audio/x-ms-wma",
	".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".png": "image/png", ".gif": "image/gif", ".webp": "image/webp",
	".bmp": "image/bmp", ".svg": "image/svg+xml", ".heic": "image/heic", ".avif": "image/avif",
	".tif": "image/tiff", ".tiff": "image/tiff", ".ico": "image/vnd.microsoft.icon",
	".pdf": "application/pdf", ".txt": "text/plain", ".log": "text/plain", ".md": "text/markdown",
	".ini": "text/plain", ".cfg": "text/plain", ".csv": "text/csv", ".json": "application/json",
	".xml": "application/xml", ".html": "text/html", ".htm": "text/html", ".css": "text/css",
	".js": "text/javascript", ".py": "text/x-python", ".ps1": "text/plain", ".bat": "application/x-bat",
	".sh": "application/x-sh", ".srt": "application/x-subrip",
	".zip": "application/zip", ".7z": "application/x-7z-compressed", ".rar": "application/vnd.rar",
	".gz": "application/gzip", ".tar": "application/x-tar", ".iso": "application/x-iso9660-image",
	".exe": "application/vnd.microsoft.portable-executable", ".msi": "application/x-msi",
	".apk": "application/vnd.android.package-archive", ".jar": "application/java-archive",
	".doc": "application/msword", ".xls": "application/vnd.ms-excel", ".ppt": "application/vnd.ms-powerpoint",
	".docx": "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
	".xlsx": "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
	".pptx": "application/vnd.openxmlformats-officedocument.presentationml.presentation",
	".odt":  "application/vnd.oasis.opendocument.text", ".ods": "application/vnd.oasis.opendocument.spreadsheet",
}

func mimeOf(name string) string {
	ext := strings.ToLower(filepath.Ext(name))
	if m, ok := mimeTable[ext]; ok {
		return m
	}
	if ext == "" {
		return ""
	}
	m := mime.TypeByExtension(ext)
	if i := strings.IndexByte(m, ';'); i >= 0 {
		m = m[:i]
	}
	return strings.TrimSpace(m)
}

func nullable(s string) any {
	if s == "" {
		return nil
	}
	return s
}

func isoTime(t time.Time) string {
	return t.Local().Format("2006-01-02T15:04:05-07:00")
}

func naturalLess(a, b string) bool {
	a, b = strings.ToLower(a), strings.ToLower(b)
	for a != "" && b != "" {
		ad, bd := digitRun(a), digitRun(b)
		if ad > 0 && bd > 0 {
			x, y := strings.TrimLeft(a[:ad], "0"), strings.TrimLeft(b[:bd], "0")
			if len(x) != len(y) {
				return len(x) < len(y)
			}
			if x != y {
				return x < y
			}
			a, b = a[ad:], b[bd:]
			continue
		}
		at, bt := textRun(a), textRun(b)
		if a[:at] != b[:bt] {

			return a[:at] < b[:bt]
		}
		a, b = a[at:], b[bt:]
	}
	return len(a) < len(b)
}

func digitRun(s string) int {
	i := 0
	for i < len(s) && s[i] >= '0' && s[i] <= '9' {
		i++
	}
	return i
}

func textRun(s string) int {
	i := 0
	for i < len(s) && (s[i] < '0' || s[i] > '9') {
		i++
	}
	return i
}

var reservedNames = map[string]bool{"con": true, "prn": true, "aux": true, "nul": true}

func init() {
	for i := 1; i <= 9; i++ {
		reservedNames["com"+strconv.Itoa(i)] = true
		reservedNames["lpt"+strconv.Itoa(i)] = true
	}
}

func validName(v any) (string, error) {
	name, ok := v.(string)
	bad := !ok || name == "" || name == "." || name == ".." || len(name) > 255 ||
		strings.ContainsAny(name, `/\:*?"<>|`) || strings.HasSuffix(name, ".") || strings.HasSuffix(name, " ")
	if !bad {
		for _, r := range name {
			if r < 0x20 {
				bad = true
				break
			}
		}
		base := strings.ToLower(strings.SplitN(name, ".", 2)[0])
		bad = bad || reservedNames[strings.TrimSpace(base)]
	}
	if bad {
		return "", Fail(400, "bad_name", "Invalid name.")
	}
	return name, nil
}

func (s *Server) AddFiles(f *Files) {
	f.tasks, f.uploads = map[string]*task{}, map[string]bool{}
	q := func(c *call) url.Values { return c.req.URL.Query() }
	s.add("GET", "/v1/files/roots", "files.read", false, func(*call) (any, error) { return f.rootsView(), nil })
	s.add("GET", "/v1/files/list", "files.read", false, func(c *call) (any, error) { return f.list(q(c)) })
	s.add("GET", "/v1/files/search", "files.read", false, func(c *call) (any, error) { return f.search(q(c)) })
	s.add("GET", "/v1/files/stat", "files.read", false, func(c *call) (any, error) { return f.stat(q(c)) })
	s.add("GET", "/v1/files/thumb", "files.read", false, func(c *call) (any, error) { return f.thumb(q(c)) })
	s.add("GET", "/v1/files/content", "files.read", false, func(c *call) (any, error) { return f.content(q(c)) })
	s.add("GET", "/v1/files/recent", "files.read", false, func(*call) (any, error) { return f.recent(), nil })
	s.add("PUT", "/v1/files/upload", "files.write", false, f.upload)
	s.add("POST", "/v1/files/mkdir", "files.write", true, f.mkdir)
	s.add("POST", "/v1/files/rename", "files.write", true, f.rename)
	s.add("POST", "/v1/files/copy", "files.write", true, func(c *call) (any, error) { return f.transfer(c, "copy") })
	s.add("POST", "/v1/files/move", "files.write", true, func(c *call) (any, error) { return f.transfer(c, "move") })
	s.add("POST", "/v1/files/trash", "files.write", true, f.trash)
	s.add("GET", "/v1/tasks/{id}", "files.read", false, func(c *call) (any, error) { return f.task(c.params["id"]) })
}

func thumbSize(v string) int {
	if v == "" {
		return 256
	}
	n, err := strconv.Atoi(v)
	if err != nil {
		return 256
	}
	return max(64, min(1024, n))
}

func (f *Files) rootsView() []map[string]any {
	out := []map[string]any{}
	for _, r := range f.roots() {
		item := map[string]any{"id": r.ID, "label": r.Label, "writable": r.Writable, "free": nil, "total": nil}
		if f.Space != nil {
			if free, total, ok := f.Space(r.Path); ok {
				item["free"], item["total"] = free, total
			}
		}
		out = append(out, item)
	}
	return out
}

type fileItem struct {
	Name   string `json:"name"`
	Type   string `json:"type"`
	Mime   any    `json:"mime"`
	Size   *int64 `json:"size"`
	Mtime  string `json:"mtime"`
	IsLink bool   `json:"is_link"`
	Hidden bool   `json:"hidden"`
	Thumb  bool   `json:"thumb"`
	mime   string
	at     time.Time
}

func isLink(info fs.FileInfo) bool {

	return info.Mode()&(os.ModeSymlink|os.ModeIrregular) != 0
}

func (f *Files) item(root Root, dir string, info fs.FileInfo, hidden bool) fileItem {
	path := filepath.Join(dir, info.Name())
	link := isLink(info)
	st := info
	kind := "other"
	switch {
	case info.IsDir() && !link:
		kind = "dir"
	case info.Mode().IsRegular():
		kind = "file"
	}
	if link {

		kind = "link"
		if real, err := f.real(path); err == nil && within(root.Path, real) && !f.blocked(real) {
			if target, err := os.Stat(real); err == nil {
				st = target
				if target.IsDir() {
					kind = "dir"
				} else if target.Mode().IsRegular() {
					kind = "file"
				}
			}
		}
	}
	m := mimeOf(info.Name())
	if kind == "dir" {
		m = "inode/directory"
	}
	it := fileItem{Name: info.Name(), Type: kind, Mime: nullable(m), Mtime: isoTime(st.ModTime()), IsLink: link,
		Hidden: hidden, mime: m, at: st.ModTime()}
	if kind == "file" {
		size := st.Size()
		it.Size = &size
		it.Thumb = f.Thumbs != nil && f.Thumbs.Can(m)
	}
	return it
}

func (f *Files) list(q url.Values) (any, error) {
	root, real, err := f.resolve(q.Get("root"), q.Get("path"), false, true)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(real)
	if err != nil || !info.IsDir() {
		return nil, Fail(400, "not_a_folder", "This is not a folder.")
	}
	showHidden := q.Get("hidden") == "1"
	entries, err := os.ReadDir(real)
	if err != nil {
		return nil, Fail(403, "forbidden", "No permission to open this folder.")
	}
	items := []fileItem{}
	for _, e := range entries {
		path := filepath.Join(real, e.Name())
		info, err := e.Info()
		if err != nil {
			continue
		}
		if strings.HasPrefix(e.Name(), partPrefix) {
			if f.now().Sub(info.ModTime()) > partMaxAge && os.Remove(path) == nil {
				Log.Info("removed abandoned upload: " + e.Name())
			}
			continue
		}
		hidden := f.hidden(path, info)
		if (hidden && !showHidden) || f.blocked(path) {
			continue
		}
		items = append(items, f.item(root, real, info, hidden))
	}
	var less func(a, b fileItem) bool
	switch q.Get("sort") {
	case "", "name":
		less = func(a, b fileItem) bool { return naturalLess(a.Name, b.Name) }
	case "mtime":
		less = func(a, b fileItem) bool { return a.at.Before(b.at) }
	case "size":
		size := func(i fileItem) int64 {
			if i.Size == nil {
				return 0
			}
			return *i.Size
		}
		less = func(a, b fileItem) bool { return size(a) < size(b) }
	case "type":
		kind := func(i fileItem) string {
			if i.mime == "" {
				return "~"
			}
			return i.mime
		}
		less = func(a, b fileItem) bool {
			if kind(a) != kind(b) {
				return kind(a) < kind(b)
			}
			return naturalLess(a.Name, b.Name)
		}
	default:
		return nil, Fail(400, "bad_request", "Invalid sort order.")
	}
	if q.Get("order") == "desc" {
		asc := less
		less = func(a, b fileItem) bool { return asc(b, a) }
	}
	sort.SliceStable(items, func(i, j int) bool { return less(items[i], items[j]) })

	if q.Get("dirs") != "mixed" {
		sort.SliceStable(items, func(i, j int) bool { return items[i].Type == "dir" && items[j].Type != "dir" })
	}
	offset := 0
	if c := q.Get("cursor"); c != "" {
		if offset, err = strconv.Atoi(c); err != nil || offset < 0 {
			return nil, Fail(400, "bad_request", "Invalid cursor.")
		}
	}
	page := items[min(offset, len(items)):min(offset+filesPage, len(items))]
	var cursor any
	if offset+filesPage < len(items) {
		cursor = strconv.Itoa(offset + filesPage)
	}
	return map[string]any{"root": root.ID, "path": relOf(root, real), "writable": root.Writable, "items": page,
		"total": len(items), "cursor": cursor}, nil
}

func (f *Files) search(q url.Values) (any, error) {
	root, base, err := f.resolve(q.Get("root"), q.Get("path"), false, true)
	if err != nil {
		return nil, err
	}
	needle := strings.ToLower(strings.TrimSpace(q.Get("q")))
	if len([]rune(needle)) < 2 {
		return nil, Fail(400, "bad_request", "Type at least two letters.")
	}
	showHidden := q.Get("hidden") == "1"
	deadline := time.Now().Add(searchTime)
	results := []map[string]any{}
	truncated := false
	var walk func(dir string, depth int) bool
	walk = func(dir string, depth int) bool {
		if time.Now().After(deadline) || len(results) >= searchMax {
			truncated = true
			return false
		}
		entries, err := os.ReadDir(dir)
		if err != nil {
			return true
		}
		var subdirs []string
		for _, e := range entries {
			path := filepath.Join(dir, e.Name())
			info, err := e.Info()
			if err != nil || strings.HasPrefix(e.Name(), partPrefix) {
				continue
			}
			if (f.hidden(path, info) && !showHidden) || f.blocked(path) || isLink(info) {
				continue
			}
			isDir := info.IsDir()
			if strings.Contains(strings.ToLower(e.Name()), needle) {
				m := mimeOf(e.Name())
				item := map[string]any{"name": e.Name(), "path": relOf(root, path), "type": "file", "mime": nil,
					"size": nil, "mtime": isoTime(info.ModTime()), "thumb": false}
				if isDir {
					item["type"], item["mime"] = "dir", "inode/directory"
				} else {
					item["mime"], item["size"] = nullable(m), info.Size()
					item["thumb"] = f.Thumbs != nil && f.Thumbs.Can(m)
				}
				results = append(results, item)
				if len(results) >= searchMax {
					truncated = true
					return false
				}
			}
			if isDir && depth < searchDepth {
				subdirs = append(subdirs, path)
			}
		}
		for _, d := range subdirs {
			if !walk(d, depth+1) {
				return false
			}
		}
		return true
	}
	walk(base, 0)
	return map[string]any{"root": root.ID, "items": results, "truncated": truncated}, nil
}

func (f *Files) stat(q url.Values) (any, error) {
	root, real, err := f.resolve(q.Get("root"), q.Get("path"), false, true)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(real)
	if err != nil {
		return nil, Fail(404, "not_found", "Not found.")
	}
	name := filepath.Base(real)
	if relOf(root, real) == "" {
		name = root.Label
	}
	out := map[string]any{"name": name, "path": relOf(root, real), "type": "file", "mime": nil, "size": nil,
		"mtime": isoTime(info.ModTime()), "writable": root.Writable}
	if info.IsDir() {
		out["type"], out["mime"] = "dir", "inode/directory"
		return out, nil
	}
	m := mimeOf(real)
	out["mime"], out["size"] = nullable(m), info.Size()
	if kind := strings.SplitN(m, "/", 2)[0]; kind == "image" || kind == "video" || kind == "audio" {
		if p, ok := f.Media.probe(real); ok {
			for _, s := range p.Streams {
				if s.Width > 0 && s.Height > 0 {
					out["width"], out["height"] = s.Width, s.Height
					break
				}
			}
			if d := p.duration(); d != nil {
				out["duration"] = *d
			}
		}
	}
	return out, nil
}

func (f *Files) thumb(q url.Values) (any, error) {
	_, real, err := f.resolve(q.Get("root"), q.Get("path"), false, true)
	if err != nil {
		return nil, err
	}
	info, err := os.Stat(real)
	if err != nil || !info.Mode().IsRegular() || f.Thumbs == nil {
		return nil, Fail(404, "no_thumbnail", "No thumbnail.")
	}
	data, ok := f.Thumbs.Get(real, info, mimeOf(real), thumbSize(q.Get("size")))
	if !ok {
		return nil, Fail(404, "no_thumbnail", "No thumbnail.")
	}
	return pngReply(data), nil
}

func pngReply(data []byte) rawReply {
	return func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "image/png")
		w.Header().Set("Cache-Control", "private, max-age=86400")
		w.Header().Set("Content-Length", strconv.Itoa(len(data)))
		w.WriteHeader(http.StatusOK)
		w.Write(data)
	}
}

func openRegular(path string) (*os.File, os.FileInfo, error) {
	before, err := os.Stat(path)
	if err != nil {
		return nil, nil, Fail(404, "not_found", "Not found.")
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, nil, Fail(404, "not_found", "Not found.")
	}
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || !os.SameFile(before, info) {
		file.Close()
		return nil, nil, Fail(403, "forbidden", "Regular files only.")
	}
	return file, info, nil
}

func rfc5987(name string) string {
	var b strings.Builder
	for _, c := range []byte(name) {
		if c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || strings.IndexByte("-._~", c) >= 0 {
			b.WriteByte(c)
		} else {
			fmt.Fprintf(&b, "%%%02X", c)
		}
	}
	return b.String()
}

func fileReply(file *os.File, info os.FileInfo, contentType string, extra map[string]string) rawReply {
	return func(w http.ResponseWriter, r *http.Request) {
		defer file.Close()
		h := w.Header()
		h.Set("ETag", fmt.Sprintf(`"%x-%x"`, info.ModTime().UnixNano(), info.Size()))
		h.Set("Cache-Control", "private, max-age=0, must-revalidate")
		h.Set("Content-Type", contentType)
		for k, v := range extra {
			h.Set(k, v)
		}
		http.ServeContent(w, r, "", info.ModTime(), file)
	}
}

func (f *Files) content(q url.Values) (any, error) {
	_, real, err := f.resolve(q.Get("root"), q.Get("path"), false, true)
	if err != nil {
		return nil, err
	}
	file, info, err := openRegular(real)
	if err != nil {
		return nil, err
	}
	disposition := "attachment"
	if q.Get("inline") == "1" {
		disposition = "inline"
	}
	kind := mimeOf(real)
	if kind == "" {
		kind = "application/octet-stream"
	}
	return fileReply(file, info, kind, map[string]string{
		"Content-Disposition": disposition + "; filename*=UTF-8''" + rfc5987(filepath.Base(real))}), nil
}

func (f *Files) recent() []map[string]any {
	out := []map[string]any{}
	if f.Recent == nil {
		return out
	}
	roots := f.roots()
	seen := map[string]bool{}
	for _, entry := range f.Recent() {
		real, err := f.real(entry.Path)
		if err != nil || seen[pathKey(real)] || f.blocked(real) {
			continue
		}
		info, err := os.Stat(real)
		if err != nil || !info.Mode().IsRegular() {
			continue
		}
		for _, r := range roots {
			if within(r.Path, real) && pathKey(r.Path) != pathKey(real) {
				seen[pathKey(real)] = true
				m := mimeOf(real)
				out = append(out, map[string]any{"root": r.ID, "path": relOf(r, real), "name": filepath.Base(real),
					"mime": nullable(m), "when": isoTime(entry.When), "thumb": f.Thumbs != nil && f.Thumbs.Can(m),
					"_at": entry.When})
				break
			}
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i]["_at"].(time.Time).After(out[j]["_at"].(time.Time)) })
	if len(out) > 50 {
		out = out[:50]
	}
	for _, item := range out {
		delete(item, "_at")
	}
	return out
}

func str(body map[string]any, key string) string {
	v, _ := body[key].(string)
	return v
}

func (f *Files) mkdir(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	root, folder, err := f.resolve(str(body, "root"), str(body, "path"), true, true)
	if err != nil {
		return nil, err
	}
	name, err := validName(body["name"])
	if err != nil {
		return nil, err
	}
	target := filepath.Join(folder, name)
	if f.blocked(target) {
		return nil, Fail(403, "forbidden", "This name is blocked in the app.")
	}
	if err := os.Mkdir(target, 0o755); err != nil {
		if errors.Is(err, fs.ErrExist) {
			return nil, Fail(409, "exists", "Something with that name already exists.")
		}
		return nil, Fail(409, "conflict", "Could not create the folder: "+errText(err))
	}
	return map[string]any{"root": root.ID, "path": relOf(root, target)}, nil
}

func (f *Files) rename(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	root, real, err := f.resolve(str(body, "root"), str(body, "path"), true, true)
	if err != nil {
		return nil, err
	}
	if relOf(root, real) == "" {
		return nil, Fail(400, "bad_request", "The root cannot be renamed.")
	}
	name, err := validName(body["new_name"])
	if err != nil {
		return nil, err
	}
	target := filepath.Join(filepath.Dir(real), name)
	if f.blocked(target) {
		return nil, Fail(403, "forbidden", "This name is blocked in the app.")
	}

	if lexists(target) && pathKey(target) != pathKey(real) {
		return nil, Fail(409, "exists", "Something with that name already exists.")
	}
	if err := os.Rename(real, target); err != nil {
		return nil, Fail(409, "conflict", "Could not rename: "+errText(err))
	}
	return map[string]any{"root": root.ID, "path": relOf(root, target)}, nil
}

func (f *Files) trash(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	items, ok := body["items"].([]any)
	if !ok || len(items) == 0 || len(items) > transferLimit {
		return nil, Fail(400, "bad_request", "Send 1 to 500 items.")
	}
	errs := []string{}
	var paths, labels []string
	for _, raw := range items {
		item, _ := raw.(map[string]any)
		label := str(item, "path")
		if item == nil {
			errs = append(errs, "invalid item")
			continue
		}
		root, real, err := f.resolve(str(item, "root"), label, true, true)
		if err == nil && relOf(root, real) == "" {
			err = Fail(400, "bad_request", "The root cannot be sent to the recycle bin.")
		}
		if err != nil {
			errs = append(errs, label+": "+err.Error())
			continue
		}
		paths, labels = append(paths, real), append(labels, label)
	}
	done := 0
	if len(paths) > 0 {
		if f.Trash == nil {
			return nil, Fail(503, "unavailable", "The recycle bin is not available.")
		}
		for i, e := range f.Trash(paths) {
			if e != nil {
				errs = append(errs, labels[i]+": "+e.Error())
			} else {
				done++
			}
		}
	}
	return map[string]any{"trashed": done, "errors": errs}, nil
}

func errText(err error) string {
	var pe *fs.PathError
	if errors.As(err, &pe) {
		return pe.Err.Error()
	}
	var le *os.LinkError
	if errors.As(err, &le) {
		return le.Err.Error()
	}
	return err.Error()
}

func (f *Files) upload(c *call) (any, error) {
	q := c.req.URL.Query()
	root, folder, err := f.resolve(q.Get("root"), q.Get("path"), true, true)
	if err != nil {
		return nil, err
	}
	if info, err := os.Stat(folder); err != nil || !info.IsDir() {
		return nil, Fail(400, "not_a_folder", "The destination is not a folder.")
	}
	name, err := validName(q.Get("name"))
	if err != nil {
		return nil, err
	}
	uid := q.Get("id")
	if !uploadID.MatchString(uid) {
		return nil, Fail(400, "bad_request", "Invalid upload identifier.")
	}
	m := contentRange.FindStringSubmatch(c.req.Header.Get("Content-Range"))
	if m == nil {
		return nil, Fail(400, "bad_request", "Missing Content-Range (bytes start-end/total).")
	}
	total, _ := strconv.ParseInt(m[3], 10, 64)
	part := filepath.Join(folder, partPrefix+uid+".part")
	f.mu.Lock()
	if f.uploads[uid] {
		f.mu.Unlock()
		return nil, Fail(409, "busy", "This upload is already receiving another part.")
	}
	f.uploads[uid] = true
	f.mu.Unlock()
	defer func() {
		f.mu.Lock()
		delete(f.uploads, uid)
		f.mu.Unlock()
	}()
	var received int64
	if info, err := os.Lstat(part); err == nil {
		received = info.Size()
	}
	state := func(done bool) map[string]any {
		return map[string]any{"upload_id": uid, "received": received, "total": total, "done": done}
	}
	if m[1] == "" {
		return state(false), nil
	}
	start, _ := strconv.ParseInt(m[1], 10, 64)
	end, _ := strconv.ParseInt(m[2], 10, 64)
	size := c.req.ContentLength
	if start != received {
		return nil, Fail(409, "offset", fmt.Sprintf("The PC has %d bytes of this upload; resume from there.", received))
	}
	if end < start || end >= total || end-start+1 != size {
		return nil, Fail(400, "bad_request", "Content-Range does not match the body.")
	}
	if f.Space != nil {
		if free, _, ok := f.Space(folder); ok && free < uint64(total-received)+64<<20 {
			return nil, Fail(507, "no_space", "No space left on the destination disk.")
		}
	}
	out, err := os.OpenFile(part, os.O_WRONLY|os.O_CREATE|os.O_APPEND, 0o644)
	if err != nil {
		return nil, Fail(409, "conflict", "Could not write: "+errText(err))
	}
	n, err := io.CopyN(out, c.req.Body, size)
	if err == nil {

		err = out.Sync()
	}
	out.Close()
	if err != nil || n != size {
		os.Truncate(part, received)
		return nil, Fail(400, "bad_request", "The part arrived incomplete; send it again.")
	}
	received = end + 1
	if received < total {
		return state(false), nil
	}
	conflict := q.Get("conflict")
	if conflict == "" {
		conflict = "rename"
	}
	final, err := f.freeName(folder, name, conflict)
	if err != nil {
		return nil, err
	}
	if err := os.Rename(part, final); err != nil {
		return nil, Fail(409, "conflict", "Could not finish the upload: "+errText(err))
	}
	out2 := state(true)
	out2["path"] = relOf(root, final)
	return out2, nil
}

func (f *Files) freeName(folder, name, conflict string) (string, error) {
	target := filepath.Join(folder, name)
	if f.blocked(target) {
		return "", Fail(403, "forbidden", "This name is blocked in the app.")
	}
	if !lexists(target) || conflict == "replace" {
		return target, nil
	}
	if conflict != "rename" {
		return "", Fail(409, "exists", "A file with that name already exists.")
	}
	stem, ext := name, ""
	if i := strings.LastIndexByte(name, '.'); i > 0 {
		stem, ext = name[:i], name[i:]
	}
	for n := 2; n < 1000; n++ {
		candidate := filepath.Join(folder, fmt.Sprintf("%s (%d)%s", stem, n, ext))
		if !lexists(candidate) {
			return candidate, nil
		}
	}
	return "", Fail(409, "exists", "Too many identical names in this folder.")
}

type task struct {
	mu       sync.Mutex
	id, kind string
	state    string
	total    int64
	done     int64
	current  string
	errors   []string
	finished time.Time
}

func (t *task) view() map[string]any {
	t.mu.Lock()
	defer t.mu.Unlock()
	errs := append([]string{}, t.errors[:min(20, len(t.errors))]...)
	return map[string]any{"id": t.id, "kind": t.kind, "state": t.state, "total_bytes": t.total,
		"done_bytes": t.done, "current": t.current, "errors": errs}
}

func (t *task) add(n int64) {
	t.mu.Lock()
	t.done += n
	t.mu.Unlock()
}

func (t *task) fail(msg string) {
	t.mu.Lock()
	t.errors = append(t.errors, msg)
	t.mu.Unlock()
}

func (f *Files) task(id string) (any, error) {
	f.mu.Lock()
	for k, t := range f.tasks {
		t.mu.Lock()
		old := !t.finished.IsZero() && f.now().Sub(t.finished) > taskKeep
		t.mu.Unlock()
		if old {
			delete(f.tasks, k)
		}
	}
	t, ok := f.tasks[id]
	f.mu.Unlock()
	if !ok {
		return nil, Fail(404, "not_found", "Task not found or too old.")
	}
	return t.view(), nil
}

func newID() string {
	buf := make([]byte, 6)
	rand.Read(buf)
	return hex.EncodeToString(buf)
}

func (f *Files) transfer(c *call, kind string) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	items, _ := body["items"].([]any)
	dest, _ := body["dest"].(map[string]any)
	conflict := str(body, "conflict")
	if conflict == "" {
		conflict = "rename"
	}
	if (conflict != "skip" && conflict != "rename" && conflict != "replace") || len(items) == 0 || len(items) > transferLimit {
		return nil, Fail(400, "bad_request", "Invalid items or conflict.")
	}
	_, folder, err := f.resolve(str(dest, "root"), str(dest, "path"), true, true)
	if err != nil {
		return nil, err
	}
	if info, err := os.Stat(folder); err != nil || !info.IsDir() {
		return nil, Fail(400, "not_a_folder", "The destination is not a folder.")
	}
	var sources []string
	for _, raw := range items {
		item, _ := raw.(map[string]any)
		root, real, err := f.resolve(str(item, "root"), str(item, "path"), kind == "move", true)
		if err != nil {
			return nil, err
		}
		if relOf(root, real) == "" {
			return nil, Fail(400, "bad_request", "A whole root cannot be copied or moved.")
		}
		if within(real, folder) {
			return nil, Fail(400, "bad_request", "A folder cannot be put inside itself.")
		}
		sources = append(sources, real)
	}
	t := &task{id: newID(), kind: kind, state: "running"}
	f.mu.Lock()
	f.tasks[t.id] = t
	f.mu.Unlock()
	go f.runTransfer(t, sources, folder, conflict)
	return map[string]any{"task": t.id}, nil
}

func (f *Files) runTransfer(t *task, sources []string, dest, conflict string) {
	defer func() {
		if r := recover(); r != nil {
			Log.Error(fmt.Sprintf("task %s crashed: %v", t.id, r))
			t.fail(fmt.Sprint(r))
		}
		t.mu.Lock()
		if len(t.errors) == 0 {
			t.state = "done"
		} else {
			t.state = "failed"
		}
		t.current, t.finished = "", f.now()
		t.mu.Unlock()
	}()
	var total int64
	for _, s := range sources {
		total += treeSize(s)
	}
	t.mu.Lock()
	t.total = total
	t.mu.Unlock()
	for _, src := range sources {
		name := filepath.Base(src)
		t.mu.Lock()
		t.current = name
		t.mu.Unlock()
		target := filepath.Join(dest, name)
		if lexists(target) {
			switch conflict {
			case "skip":
				t.add(treeSize(src))
				continue
			case "rename":
				var err error
				if target, err = f.freeName(dest, name, "rename"); err != nil {
					t.fail(name + ": " + err.Error())
					continue
				}
			}
		}
		var err error
		targetIsDir := false
		if info, e := os.Stat(target); e == nil && info.IsDir() {
			targetIsDir = true
		}
		if t.kind == "move" && sameVolume(src, dest) && !targetIsDir {
			if err = os.Rename(src, target); err == nil {
				t.add(treeSize(target))
			}
		} else {
			err = f.copy(t, src, target)
			if err == nil && t.kind == "move" {
				err = os.RemoveAll(src)
			}
		}
		if err != nil {
			t.fail(name + ": " + errText(err))
		}
	}
}

func sameVolume(a, b string) bool {
	return strings.EqualFold(filepath.VolumeName(a), filepath.VolumeName(b))
}

func treeSize(path string) int64 {
	info, err := os.Lstat(path)
	if err != nil {
		return 0
	}
	if !info.IsDir() || isLink(info) {
		return info.Size()
	}
	var total int64
	filepath.WalkDir(path, func(_ string, d fs.DirEntry, err error) error {
		if err == nil && !d.IsDir() {
			if i, e := d.Info(); e == nil && i.Mode().IsRegular() {
				total += i.Size()
			}
		}
		return nil
	})
	return total
}

func (f *Files) copy(t *task, src, target string) error {
	info, err := os.Lstat(src)
	if err != nil {
		return err
	}
	if isLink(info) {
		return errors.New("system shortcuts (links and junctions) are not copied")
	}
	if info.IsDir() {
		if err := os.MkdirAll(target, 0o755); err != nil {
			return err
		}
		entries, err := os.ReadDir(src)
		if err != nil {
			return err
		}
		for _, e := range entries {
			from := filepath.Join(src, e.Name())
			if f.blocked(from) || strings.HasPrefix(e.Name(), partPrefix) {
				continue
			}
			if err := f.copy(t, from, filepath.Join(target, e.Name())); err != nil {
				return err
			}
		}
		os.Chtimes(target, info.ModTime(), info.ModTime())
		return nil
	}
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()
	temp := target + ".featheryone-copy"
	out, err := os.Create(temp)
	if err != nil {
		return err
	}
	buf := make([]byte, 1<<20)
	for {
		n, rerr := in.Read(buf)
		if n > 0 {
			if _, werr := out.Write(buf[:n]); werr != nil {
				out.Close()
				os.Remove(temp)
				return werr
			}
			t.add(int64(n))
		}
		if rerr == io.EOF {
			break
		}
		if rerr != nil {
			out.Close()
			os.Remove(temp)
			return rerr
		}
	}
	if err := out.Close(); err != nil {
		os.Remove(temp)
		return err
	}
	os.Chtimes(temp, info.ModTime(), info.ModTime())
	if err := os.Rename(temp, target); err != nil {
		os.Remove(temp)
		return err
	}
	return nil
}
