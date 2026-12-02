package link

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"strconv"
	"strings"
	"time"
)

const APIVersion = 1

type APIError struct {
	Status  int
	Code    string
	Message string
	Header  map[string]string
}

func (e *APIError) Error() string { return e.Message }

func Fail(status int, code, message string) *APIError {
	return &APIError{Status: status, Code: code, Message: message}
}

type Status struct {
	OS         string      `json:"os"`
	Time       string      `json:"time"`
	Health     Health      `json:"health"`
	Connection *Connection `json:"connection"`
	CPU        CPU         `json:"cpu"`
	GPU        []GPU       `json:"gpu"`
	Memory     Memory      `json:"memory"`
	Disks      []Disk      `json:"disks"`
	Desktop    Desktop     `json:"desktop"`
	Session    string      `json:"session"`
	Game       *Game       `json:"game"`
	Replay     Replay      `json:"replay"`
	Audio      AudioLevel  `json:"audio"`
	Linux      *LinuxInfo  `json:"linux"`
	System     System      `json:"system"`
	Warnings   []string    `json:"warnings"`
}

type Health struct {
	Level   string   `json:"level"`
	Reasons []string `json:"reasons"`
}

type CPU struct {
	Usage *float64 `json:"usage"`
	Temp  *float64 `json:"temp"`
}

type GPU struct {
	Name        string   `json:"name"`
	Busy        *int     `json:"busy"`
	Temp        *float64 `json:"temp"`
	Junction    *float64 `json:"junction"`
	PowerW      *float64 `json:"power_w"`
	VRAMUsedMB  int      `json:"vram_used_mb"`
	VRAMTotalMB int      `json:"vram_total_mb"`
}

type Memory struct {
	Total     uint64 `json:"total"`
	Available uint64 `json:"available"`
	Used      uint64 `json:"used"`
}

type Disk struct {
	ID      string  `json:"id"`
	Label   string  `json:"label"`
	Mounted bool    `json:"mounted"`
	Free    *uint64 `json:"free"`
	Total   *uint64 `json:"total"`
}

type Desktop struct {
	Locked *bool `json:"locked"`
}

type Game struct {
	Title string `json:"title"`
	Class string `json:"class"`
}

type Replay struct {
	Active  *bool `json:"active"`
	Seconds *int  `json:"seconds"`
}

type AudioLevel struct {
	Volume   *int  `json:"volume"`
	Muted    *bool `json:"muted"`
	MicMuted *bool `json:"mic_muted"`
}

type LinuxInfo struct {
	Host string `json:"host"`
}

type System struct {
	Name    string `json:"name"`
	Version string `json:"version"`
	Uptime  int64  `json:"uptime"`
}

type AudioOutput struct {
	Name        string `json:"name"`
	Description string `json:"description"`
	Default     bool   `json:"default"`
	Volume      *int   `json:"volume"`
	Muted       bool   `json:"muted"`
}

type AudioState struct {
	Volume   *int          `json:"volume"`
	Muted    *bool         `json:"muted"`
	MicMuted *bool         `json:"mic_muted"`
	Outputs  []AudioOutput `json:"outputs"`
}

const (
	SessionLogin  = "login"
	SessionLocked = "locked"
	SessionActive = "active"
)

type Machine interface {
	Snapshot() Status
	Session() string
	Game() *Game
	Audio() (AudioState, error)
	SetVolume(level int) error
	SetMute(muted bool) error
	SetOutput(id string) error
	SetMic(muted bool) error
	Lock() error
	CanBoot(target string) bool
	Power(action string) error
}

type Server struct {
	Tailnet Tailnet
	Devices *Devices
	Machine Machine
	Confirm *Confirmations
	Limit   *Limiter
	Now     func() time.Time
	routes  []route
}

type route struct {
	method string
	path   []string
	scope  string
	action bool
	handle func(*call) (any, error)
}

type call struct {
	req    *http.Request
	peer   *Peer
	device Device
	params map[string]string
}

type accepted struct{}

type rawReply func(w http.ResponseWriter, r *http.Request)

var powerActions = map[string]bool{"poweroff": true, "reboot": true, "linux": true}

func (s *Server) add(method, path, scope string, action bool, h func(*call) (any, error)) {
	s.routes = append(s.routes, route{method, segments(path), scope, action, h})
}

func NewServer(t Tailnet, d *Devices, m Machine, now func() time.Time) *Server {
	s := &Server{Tailnet: t, Devices: d, Machine: m, Confirm: NewConfirmations(now), Limit: NewLimiter(now), Now: now}
	add := s.add
	add("GET", "/v1/ping", "", false, s.ping)
	add("GET", "/v1/devices", "read", false, s.devices)
	add("DELETE", "/v1/devices/{id}", "read", false, func(*call) (any, error) {
		return nil, Fail(409, "linux_only", "To unpair, use the app with the PC on Linux.")
	})
	add("GET", "/v1/status", "read", false, s.status)
	add("GET", "/v1/audio", "read", false, func(*call) (any, error) { return s.Machine.Audio() })
	add("POST", "/v1/audio/volume", "control", false, s.volume)
	add("POST", "/v1/audio/mute", "control", false, s.mute)
	add("POST", "/v1/audio/output", "control", true, s.output)
	add("POST", "/v1/audio/mic", "control", true, s.mic)
	add("POST", "/v1/session/lock", "control", true, func(*call) (any, error) { return nil, s.Machine.Lock() })
	add("GET", "/v1/replay", "read", false, func(*call) (any, error) {
		return map[string]any{"active": nil, "seconds": nil, "latest": nil}, nil
	})
	add("POST", "/v1/actions/{action}/prepare", "power", false, s.prepare)
	add("POST", "/v1/actions/{action}/execute", "power", true, s.execute)
	return s
}

func segments(path string) []string {
	return strings.Split(strings.Trim(path, "/"), "/")
}

func (s *Server) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	body, err := s.handle(r)
	var apiErr *APIError
	if errors.As(err, &apiErr) {
		for k, v := range apiErr.Header {
			w.Header().Set(k, v)
		}
		writeJSON(w, apiErr.Status, map[string]string{"error": apiErr.Code, "message": apiErr.Message})
		return
	}
	if err != nil {
		Log.Error(r.Method + " " + r.URL.Path + ": " + err.Error())
		writeJSON(w, 500, map[string]string{"error": "internal", "message": "The Windows service failed on this request."})
		return
	}
	switch reply := body.(type) {
	case nil:
		w.WriteHeader(http.StatusNoContent)
	case rawReply:
		reply(w, r)
	case accepted:
		writeJSON(w, http.StatusAccepted, map[string]bool{"accepted": true})
	default:
		writeJSON(w, http.StatusOK, body)
	}
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	w.WriteHeader(status)
	json.NewEncoder(w).Encode(body)
}

func (s *Server) handle(r *http.Request) (any, error) {
	if err := s.checkOrigin(r); err != nil {
		return nil, err
	}
	peer, err := s.peer(r)
	if err != nil {
		return nil, err
	}
	rt, params, err := s.match(r.Method, r.URL.Path)
	if err != nil {
		return nil, err
	}
	c := &call{req: r, peer: peer, params: params}
	if err := s.authorize(c, rt); err != nil {
		return nil, err
	}
	return rt.handle(c)
}

func (s *Server) checkOrigin(r *http.Request) error {
	if r.Header.Get("Origin") != "" {
		return Fail(403, "forbidden", "Browser requests are not accepted.")
	}
	host := strings.ToLower(r.Host)
	if h, _, err := net.SplitHostPort(host); err == nil {
		host = h
	}
	host = strings.Trim(host, "[]")
	names, err := s.Tailnet.HostNames()
	if err != nil {
		return err
	}
	if host == "" || !names[host] {
		return Fail(403, "forbidden", "Unknown host.")
	}
	return nil
}

func (s *Server) peer(r *http.Request) (*Peer, error) {

	ip, port, err := net.SplitHostPort(r.RemoteAddr)
	if err != nil {
		return nil, Fail(403, "not_tailnet", "Only tailnet devices can use the PC.")
	}
	peer, err := s.Tailnet.Whois(ip, port)
	if err != nil {
		return nil, err
	}
	if peer == nil {
		Log.Warn("denied " + ip + ": outside the tailnet")
		return nil, Fail(403, "not_tailnet", "Only tailnet devices can use the PC.")
	}
	owner, err := s.Tailnet.Owner()
	if err != nil {
		return nil, err
	}
	if peer.User != owner {
		Log.Warn("denied " + ip + " (" + peer.Name + "): node of another user")
		return nil, Fail(403, "forbidden", "This device does not belong to the PC owner.")
	}
	return peer, nil
}

func (s *Server) match(method, path string) (route, map[string]string, error) {
	got := segments(path)
	var allowed []string
	for _, rt := range s.routes {
		if len(rt.path) != len(got) {
			continue
		}
		params := map[string]string{}
		ok := true
		for i, want := range rt.path {
			if strings.HasPrefix(want, "{") {
				if got[i] == "" {
					ok = false
					break
				}
				params[strings.Trim(want, "{}")] = got[i]
			} else if want != got[i] {
				ok = false
				break
			}
		}
		if !ok {
			continue
		}
		if rt.method == method {
			return rt, params, nil
		}
		allowed = append(allowed, rt.method)
	}
	if len(allowed) > 0 {
		e := Fail(405, "method_not_allowed", "Method not allowed on this route.")
		e.Header = map[string]string{"Allow": strings.Join(allowed, ", ")}
		return route{}, nil, e
	}
	return route{}, nil, linuxOnly(path)
}

func linuxOnly(path string) error {
	has := func(prefix string) bool { return strings.HasPrefix(path, prefix) }
	msg := "This only exists with the PC on Linux."
	switch {
	case has("/v1/clips"), has("/v1/edits"):
		msg = "The clip editor lives on Linux. The PC is on Windows right now."
	case has("/v1/files"), has("/v1/tasks"):
		msg = "Files only exist with the PC on Linux."
	case has("/v1/system"):
		msg = "Backups and snapshots are a Linux feature. The PC is on Windows right now."
	case has("/v1/appearance"), has("/v1/theme"), has("/v1/wallpaper"):
		msg = "Wallpaper and colors are a Linux feature. The PC is on Windows right now."
	case has("/v1/replay"):
		msg = "Windows replay is not connected to the app."
	case has("/v1/pair"):
		msg = "Pair with the PC on Linux; Windows uses the same pairing."
	case !has("/v1/"):
		return Fail(404, "not_found", "Route not found.")
	}
	return Fail(404, "linux_only", msg)
}

func (s *Server) authorize(c *call, rt route) error {
	if rt.scope == "" {
		return s.limit("node:"+c.peer.Node, 10, 20)
	}
	device, ok := s.Devices.ByNode(c.peer.Node)
	if !ok {
		return Fail(403, "not_paired", "This device is not paired with the PC.")
	}
	token, ok := bearer(c.req)
	if !ok || !device.tokenMatches(token) {
		Log.Warn("invalid token from " + c.peer.Name)
		return Fail(401, "unauthenticated", "Invalid pairing. Pair the device again from Linux.")
	}
	if !device.can(rt.scope) {
		return Fail(403, "forbidden", "This device is not allowed to do that.")
	}
	if err := s.limit("dev:"+device.ID, 20, 40); err != nil {
		return err
	}
	if rt.action {
		if err := s.limit("act:"+device.ID, 2, 2); err != nil {
			return err
		}
	}
	c.device = device
	return nil
}

func (s *Server) limit(key string, rate float64, burst int) error {
	if wait := s.Limit.Wait(key, rate, burst); wait > 0 {
		e := Fail(429, "rate_limited", "Too many requests. Try again in a moment.")
		e.Header = map[string]string{"Retry-After": strconv.Itoa(wait)}
		return e
	}
	return nil
}

func bearer(r *http.Request) (string, bool) {
	value := r.Header.Get("Authorization")
	if !strings.HasPrefix(value, "Bearer ") {
		return "", false
	}
	token := strings.TrimSpace(strings.TrimPrefix(value, "Bearer "))
	return token, token != ""
}

func (c *call) body() (map[string]any, error) {
	raw, err := io.ReadAll(io.LimitReader(c.req.Body, 64<<10+1))
	if err != nil {
		return nil, Fail(400, "bad_request", "Could not read the request body.")
	}
	if len(raw) > 64<<10 {
		return nil, Fail(413, "too_large", "The request body is too large.")
	}
	body := map[string]any{}
	if len(strings.TrimSpace(string(raw))) == 0 {
		return body, nil
	}
	if json.Unmarshal(raw, &body) != nil {
		return nil, Fail(400, "bad_request", "The body must be a JSON object.")
	}
	return body, nil
}

func whole(v any) (int, bool) {
	f, ok := v.(float64)
	if !ok || f != math.Trunc(f) || math.Abs(f) > 1e6 {
		return 0, false
	}
	return int(f), true
}

func (s *Server) ping(c *call) (any, error) {
	paired := false
	if token, ok := bearer(c.req); ok {
		if d, found := s.Devices.ByNode(c.peer.Node); found {
			paired = d.tokenMatches(token)
		}
	}
	return map[string]any{"service": "featheryone-link", "api": APIVersion, "paired": paired, "os": "windows"}, nil
}

func (s *Server) devices(c *call) (any, error) {
	list := []map[string]any{}
	for _, d := range s.Devices.Load().Devices {
		list = append(list, map[string]any{"id": d.ID, "name": d.Name, "node": d.Node, "node_name": d.NodeName,
			"scopes": d.Scopes, "created": d.Created, "current": d.ID == c.device.ID})
	}
	return map[string]any{"devices": list}, nil
}

func (s *Server) status(c *call) (any, error) {
	st := s.Machine.Snapshot()
	st.OS = "windows"
	st.Time = s.Now().Format(time.RFC3339)
	st.Connection = s.Tailnet.Connection(c.peer.Node)
	if host := s.Devices.Load().LinuxHost; host != "" {
		st.Linux = &LinuxInfo{Host: host}
	}
	st.Health = health(st)
	if st.GPU == nil {
		st.GPU = []GPU{}
	}
	if st.Disks == nil {
		st.Disks = []Disk{}
	}
	if st.Warnings == nil {
		st.Warnings = []string{}
	}
	return st, nil
}

func health(st Status) Health {
	h := Health{Level: "ok", Reasons: []string{}}
	for _, d := range st.Disks {
		if !d.Mounted || d.Free == nil || d.Total == nil || *d.Total == 0 {
			continue
		}
		const gib = 1 << 30
		if *d.Free < 5*gib || float64(*d.Free)/float64(*d.Total) < 0.05 {
			free := strings.Replace(fmt.Sprintf("%.1f", float64(*d.Free)/gib), ".", ",", 1)
			h.Reasons = append(h.Reasons, fmt.Sprintf("Low space on %s: %s GB free.", d.ID, free))
		}
	}
	if st.Memory.Total > 0 && float64(st.Memory.Available)/float64(st.Memory.Total) < 0.05 {
		h.Reasons = append(h.Reasons, "Memory almost full.")
	}
	if len(h.Reasons) > 0 {
		h.Level = "attention"
	}
	return h
}

func (s *Server) volumeState() (any, error) {
	a, err := s.Machine.Audio()
	if err != nil {
		return nil, err
	}
	return map[string]any{"volume": a.Volume, "muted": a.Muted}, nil
}

func (s *Server) volume(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	level, hasLevel := body["volume"]
	delta, hasDelta := body["delta"]
	var target int
	switch {
	case hasLevel:
		v, ok := whole(level)
		if !ok || v < 0 || v > 100 {
			return nil, Fail(400, "bad_request", "Volume goes from 0 to 100.")
		}
		target = v
	case hasDelta:
		d, ok := whole(delta)
		if !ok || d == 0 || d < -100 || d > 100 {
			return nil, Fail(400, "bad_request", "Delta goes from -100 to 100, excluding zero.")
		}
		a, err := s.Machine.Audio()
		if err != nil {
			return nil, err
		}
		if a.Volume == nil {
			return nil, Fail(409, "conflict", "No active audio output on the PC.")
		}
		target = max(0, min(100, *a.Volume+d))
	default:
		return nil, Fail(400, "bad_request", "Send volume or delta.")
	}
	if err := s.Machine.SetVolume(target); err != nil {
		return nil, err
	}
	return s.volumeState()
}

func boolField(body map[string]any, key string) (bool, error) {
	v, ok := body[key].(bool)
	if !ok {
		return false, Fail(400, "bad_request", key+" must be true or false.")
	}
	return v, nil
}

func (s *Server) mute(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	muted, err := boolField(body, "muted")
	if err != nil {
		return nil, err
	}
	if err := s.Machine.SetMute(muted); err != nil {
		return nil, err
	}
	return s.volumeState()
}

func (s *Server) output(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	name, _ := body["name"].(string)
	if name == "" {
		return nil, Fail(400, "bad_request", "Send the output name.")
	}
	if err := s.Machine.SetOutput(name); err != nil {
		return nil, err
	}
	return s.Machine.Audio()
}

func (s *Server) mic(c *call) (any, error) {
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	muted, err := boolField(body, "muted")
	if err != nil {
		return nil, err
	}
	if err := s.Machine.SetMic(muted); err != nil {
		return nil, err
	}
	a, err := s.Machine.Audio()
	if err != nil {
		return nil, err
	}
	return map[string]any{"mic_muted": a.MicMuted}, nil
}

func (s *Server) powerAction(c *call) (string, error) {
	action := c.params["action"]
	if !powerActions[action] {
		if action == "windows" {
			return "", Fail(409, "conflict", "The PC is already on Windows.")
		}
		return "", Fail(404, "not_found", "Unknown action.")
	}
	if action == "linux" && !s.Machine.CanBoot("linux") {
		return "", Fail(409, "conflict", "Could not find Linux in the PC boot list.")
	}
	return action, nil
}

func (s *Server) prepare(c *call) (any, error) {
	action, err := s.powerAction(c)
	if err != nil {
		return nil, err
	}
	summary := []string{}
	if g := s.Machine.Game(); g != nil {
		summary = append(summary, "A game is open: "+g.Title+".")
	}
	switch action {
	case "poweroff":
		summary = append(summary, "Open apps will be closed.")
	case "reboot":
		summary = append(summary, "The PC restarts and comes back to Windows.")
	case "linux":
		summary = append(summary, "The PC restarts straight into Linux.", "A Discord call, if any, continues on Linux.")
	}
	return map[string]any{"nonce": s.Confirm.Prepare(c.device.ID, action), "expires_in": 30, "summary": summary}, nil
}

func (s *Server) execute(c *call) (any, error) {
	action, err := s.powerAction(c)
	if err != nil {
		return nil, err
	}
	body, err := c.body()
	if err != nil {
		return nil, err
	}
	nonce, _ := body["nonce"].(string)
	if err := s.Confirm.Consume(c.device.ID, action, nonce); err != nil {
		return nil, err
	}
	Log.Info(action + " requested by " + c.device.Name)
	if err := s.Machine.Power(action); err != nil {
		return nil, err
	}
	return accepted{}, nil
}
