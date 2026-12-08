package link

import (
	"bytes"
	"context"
	"crypto/sha1"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"fmt"
	"image"
	"image/png"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	// Formats Go decodes without ffmpeg.
	_ "image/gif"
	_ "image/jpeg"

	_ "golang.org/x/image/bmp"
	"golang.org/x/image/draw"
	_ "golang.org/x/image/tiff"
	_ "golang.org/x/image/webp"
)

// Media runs ffmpeg and ffprobe. Where they live is up to whoever assembles the service (on
// Windows, a FeatheryOne folder, the PATH or whatever Medal installs); without them, clips and
// videos have no thumbnail and no duration, but they still list and play.
type Media struct {
	Find    func() (ffmpeg, ffprobe string)
	Command func(ctx context.Context, name string, args ...string) *exec.Cmd
}

func (m *Media) tools() (string, string) {
	if m == nil || m.Find == nil {
		return "", ""
	}
	return m.Find()
}

func (m *Media) command(ctx context.Context, name string, args ...string) *exec.Cmd {
	if m.Command != nil {
		return m.Command(ctx, name, args...)
	}
	return exec.CommandContext(ctx, name, args...)
}

// probeData is the ffprobe -of json output, with only what the service uses.
type probeData struct {
	Streams []struct {
		CodecType string            `json:"codec_type"`
		CodecName string            `json:"codec_name"`
		Width     int               `json:"width"`
		Height    int               `json:"height"`
		Rate      string            `json:"r_frame_rate"`
		PixFmt    string            `json:"pix_fmt"`
		Channels  int               `json:"channels"`
		Tags      map[string]string `json:"tags"`
	} `json:"streams"`
	Format struct {
		Duration string `json:"duration"`
	} `json:"format"`
}

func (m *Media) probe(path string) (*probeData, bool) {
	_, ffprobe := m.tools()
	if ffprobe == "" {
		return nil, false
	}
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	out, err := m.command(ctx, ffprobe, "-v", "error", "-show_entries",
		"format=duration:stream=codec_type,codec_name,width,height,r_frame_rate,pix_fmt,channels:stream_tags=title,handler_name",
		"-of", "json", path).Output()
	if err != nil {
		return nil, false
	}
	var data probeData
	if json.Unmarshal(out, &data) != nil {
		return nil, false
	}
	return &data, true
}

func (p *probeData) duration() *float64 {
	d, err := strconv.ParseFloat(p.Format.Duration, 64)
	if err != nil || d <= 0 {
		return nil
	}
	d = float64(int(d*100+0.5)) / 100
	return &d
}

// ---------------------------------------------------------------- thumbnails

var thumbSizes = []int{128, 256, 512, 1024}

// goImages are the formats the service decodes itself; every other image goes through ffmpeg.
var goImages = map[string]bool{"image/jpeg": true, "image/png": true, "image/gif": true, "image/bmp": true,
	"image/webp": true, "image/tiff": true}

// Thumbs stores PNG thumbnails in a service folder. The key includes the file's path, date and
// size, so a changed file gets a new thumbnail on its own; old ones are removed by pruning.
type Thumbs struct {
	Dir   string
	Media *Media

	slots   chan struct{}
	mu      sync.Mutex
	working map[string]*sync.Mutex
	writes  int
}

func NewThumbs(dir string, media *Media) *Thumbs {
	return &Thumbs{Dir: dir, Media: media, slots: make(chan struct{}, 2), working: map[string]*sync.Mutex{}}
}

func (t *Thumbs) Can(mime string) bool {
	if mime == "" {
		return false
	}
	ffmpeg, _ := t.Media.tools()
	switch {
	case goImages[mime]:
		return true
	case strings.HasPrefix(mime, "image/") && mime != "image/svg+xml":
		return ffmpeg != ""
	case strings.HasPrefix(mime, "video/"):
		return ffmpeg != ""
	}
	return false
}

// Get returns the PNG that fits in a square of size pixels, generating it if needed.
func (t *Thumbs) Get(path string, info os.FileInfo, mime string, size int) ([]byte, bool) {
	if !t.Can(mime) {
		return nil, false
	}
	box := thumbSizes[len(thumbSizes)-1]
	for _, s := range thumbSizes {
		if s >= min(size, 1024) {
			box = s
			break
		}
	}
	id := fmt.Sprintf("%s|%d|%d", pathKey(path), info.ModTime().UnixNano(), info.Size())
	sum := sha1.Sum([]byte(id))
	name := hex.EncodeToString(sum[:])
	target := filepath.Join(t.Dir, strconv.Itoa(box), name+".png")
	failed := filepath.Join(t.Dir, "fail", name)
	if data, err := os.ReadFile(target); err == nil && len(data) > 0 {
		return data, true
	}
	if _, err := os.Stat(failed); err == nil {
		return nil, false
	}
	// Two requests for the same thumbnail: the second waits and reuses the first one's result.
	t.mu.Lock()
	lock, ok := t.working[name]
	if !ok {
		lock = &sync.Mutex{}
		t.working[name] = lock
	}
	t.mu.Unlock()
	lock.Lock()
	defer func() {
		lock.Unlock()
		t.mu.Lock()
		delete(t.working, name)
		t.mu.Unlock()
	}()
	if data, err := os.ReadFile(target); err == nil && len(data) > 0 {
		return data, true
	}
	t.slots <- struct{}{}
	data, err := t.generate(path, mime, box)
	<-t.slots
	if err != nil {
		Log.Warn("thumbnail for " + filepath.Base(path) + ": " + err.Error())
		os.MkdirAll(filepath.Dir(failed), 0o755)
		os.WriteFile(failed, nil, 0o644)
		return nil, false
	}
	os.MkdirAll(filepath.Dir(target), 0o755)
	tmp := target + ".part"
	if os.WriteFile(tmp, data, 0o644) == nil && os.Rename(tmp, target) == nil {
		t.prune(filepath.Dir(target))
	}
	return data, true
}

// prune keeps each size at 4000 thumbnails at most, deleting the oldest.
func (t *Thumbs) prune(dir string) {
	t.mu.Lock()
	t.writes++
	due := t.writes%200 == 0
	t.mu.Unlock()
	if !due {
		return
	}
	entries, err := os.ReadDir(dir)
	if err != nil || len(entries) <= 4000 {
		return
	}
	type aged struct {
		name string
		at   time.Time
	}
	var all []aged
	for _, e := range entries {
		if info, err := e.Info(); err == nil {
			all = append(all, aged{e.Name(), info.ModTime()})
		}
	}
	sort.Slice(all, func(i, j int) bool { return all[i].at.After(all[j].at) })
	for _, old := range all[3500:] {
		os.Remove(filepath.Join(dir, old.name))
	}
}

func (t *Thumbs) generate(path, mime string, box int) ([]byte, error) {
	if goImages[mime] {
		if data, err := goThumb(path, box); err == nil {
			return data, nil
		} else if ffmpeg, _ := t.Media.tools(); ffmpeg == "" {
			return nil, err
		}
	}
	ffmpeg, _ := t.Media.tools()
	if ffmpeg == "" {
		return nil, fmt.Errorf("no ffmpeg")
	}
	scale := fmt.Sprintf("scale='min(iw,%d)':'min(ih,%d)':force_original_aspect_ratio=decrease", box, box)
	tries := [][]string{{"-i", path, "-vf", "thumbnail=50," + scale}}
	if strings.HasPrefix(mime, "video/") {
		// A few seconds into the video: the first frame is usually black or the start of a fade.
		// The thumbnail filter picks the most representative of the next 30 frames. A video shorter
		// than that falls back to the second attempt, from the start.
		tries = [][]string{{"-ss", "3", "-i", path, "-an", "-vf", "thumbnail=30," + scale},
			{"-i", path, "-an", "-vf", "thumbnail=30," + scale}}
	}
	for _, args := range tries {
		ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
		argv := append([]string{"-hide_banner", "-v", "error", "-nostdin"}, args...)
		argv = append(argv, "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1")
		out, err := t.Media.command(ctx, ffmpeg, argv...).Output()
		cancel()
		if err == nil && bytes.HasPrefix(out, []byte("\x89PNG")) {
			return out, nil
		}
	}
	return nil, fmt.Errorf("ffmpeg did not produce the image")
}

// goThumb shrinks the image to fit the square, never enlarging it, already rotated as the photo was taken.
func goThumb(path string, box int) ([]byte, error) {
	f, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer f.Close()
	cfg, format, err := image.DecodeConfig(f)
	if err != nil {
		return nil, err
	}
	// A huge photo would take hundreds of MB decoded; those go through ffmpeg.
	if cfg.Width*cfg.Height > 60_000_000 {
		return nil, fmt.Errorf("image too large to decode here")
	}
	if _, err := f.Seek(0, io.SeekStart); err != nil {
		return nil, err
	}
	src, _, err := image.Decode(f)
	if err != nil {
		return nil, err
	}
	orientation := 1
	if format == "jpeg" {
		f.Seek(0, io.SeekStart)
		orientation = jpegOrientation(f)
	}
	b := src.Bounds()
	w, h := b.Dx(), b.Dy()
	if w > box || h > box {
		if w >= h {
			w, h = box, max(1, h*box/w)
		} else {
			w, h = max(1, w*box/h), box
		}
	}
	dst := image.NewRGBA(image.Rect(0, 0, w, h))
	draw.BiLinear.Scale(dst, dst.Bounds(), src, b, draw.Src, nil)
	var out bytes.Buffer
	enc := png.Encoder{CompressionLevel: png.BestSpeed}
	if err := enc.Encode(&out, orient(dst, orientation)); err != nil {
		return nil, err
	}
	return out.Bytes(), nil
}

// jpegOrientation reads the EXIF Orientation tag (0x0112); 1 when there is none.
func jpegOrientation(r io.Reader) int {
	head := make([]byte, 128<<10)
	n, _ := io.ReadFull(r, head)
	head = head[:n]
	if len(head) < 4 || head[0] != 0xFF || head[1] != 0xD8 {
		return 1
	}
	for i := 2; i+4 <= len(head); {
		if head[i] != 0xFF {
			return 1
		}
		marker := head[i+1]
		length := int(binary.BigEndian.Uint16(head[i+2:]))
		if marker == 0xDA || length < 2 || i+2+length > len(head) {
			return 1
		}
		seg := head[i+4 : i+2+length]
		if marker == 0xE1 && len(seg) > 14 && string(seg[:6]) == "Exif\x00\x00" {
			return exifOrientation(seg[6:])
		}
		i += 2 + length
	}
	return 1
}

func exifOrientation(tiff []byte) int {
	if len(tiff) < 8 {
		return 1
	}
	var order binary.ByteOrder
	switch string(tiff[:2]) {
	case "II":
		order = binary.LittleEndian
	case "MM":
		order = binary.BigEndian
	default:
		return 1
	}
	ifd := int(order.Uint32(tiff[4:]))
	if ifd+2 > len(tiff) {
		return 1
	}
	count := int(order.Uint16(tiff[ifd:]))
	for i := 0; i < count; i++ {
		e := ifd + 2 + i*12
		if e+12 > len(tiff) {
			return 1
		}
		if order.Uint16(tiff[e:]) == 0x0112 {
			if v := int(order.Uint16(tiff[e+8:])); v >= 1 && v <= 8 {
				return v
			}
			return 1
		}
	}
	return 1
}

// orient applies the EXIF orientation (2 to 8: mirrors and 90° rotations).
func orient(src *image.RGBA, o int) image.Image {
	if o <= 1 || o > 8 {
		return src
	}
	b := src.Bounds()
	w, h := b.Dx(), b.Dy()
	swap := o >= 5
	dw, dh := w, h
	if swap {
		dw, dh = h, w
	}
	dst := image.NewRGBA(image.Rect(0, 0, dw, dh))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			var nx, ny int
			switch o {
			case 2:
				nx, ny = w-1-x, y
			case 3:
				nx, ny = w-1-x, h-1-y
			case 4:
				nx, ny = x, h-1-y
			case 5:
				nx, ny = y, x
			case 6:
				nx, ny = h-1-y, x
			case 7:
				nx, ny = h-1-y, w-1-x
			case 8:
				nx, ny = y, w-1-x
			}
			dst.SetRGBA(nx, ny, src.RGBAAt(b.Min.X+x, b.Min.Y+y))
		}
	}
	return dst
}
