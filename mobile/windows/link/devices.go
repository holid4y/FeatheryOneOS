package link

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"os"
	"sync"
	"time"
)

type Device struct {
	ID          string   `json:"id"`
	Name        string   `json:"name"`
	Node        string   `json:"node"`
	NodeName    string   `json:"node_name"`
	TokenSHA256 string   `json:"token_sha256"`
	Scopes      []string `json:"scopes"`
	Created     string   `json:"created"`
}

func (d Device) can(scope string) bool {
	for _, s := range d.Scopes {
		if s == scope {
			return true
		}
	}
	return false
}

func (d Device) tokenMatches(token string) bool {
	sum := sha256.Sum256([]byte(token))
	return subtle.ConstantTimeCompare([]byte(hex.EncodeToString(sum[:])), []byte(d.TokenSHA256)) == 1
}

type Export struct {
	Version   int      `json:"version"`
	LinuxHost string   `json:"linux_host"`
	Exported  string   `json:"exported"`
	Devices   []Device `json:"devices"`
}

type Devices struct {
	path    string
	mu      sync.Mutex
	modTime time.Time
	size    int64
	current Export
}

func NewDevices(path string) *Devices {
	return &Devices{path: path}
}

func (s *Devices) Load() Export {
	s.mu.Lock()
	defer s.mu.Unlock()
	info, err := os.Stat(s.path)
	if err != nil {
		s.current, s.modTime, s.size = Export{}, time.Time{}, 0
		return s.current
	}
	if info.ModTime().Equal(s.modTime) && info.Size() == s.size {
		return s.current
	}
	raw, err := os.ReadFile(s.path)
	var next Export
	if err != nil || json.Unmarshal(raw, &next) != nil || next.Version != 1 {
		Log.Warn("unreadable Linux devices file at " + s.path)
		next = Export{}
	}
	s.current, s.modTime, s.size = next, info.ModTime(), info.Size()
	return s.current
}

func (s *Devices) ByNode(node string) (Device, bool) {
	for _, d := range s.Load().Devices {
		if d.Node == node && node != "" {
			return d, true
		}
	}
	return Device{}, false
}
