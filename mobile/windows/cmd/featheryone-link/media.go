//go:build windows

package main

import (
	"context"
	"encoding/json"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"sync"
	"time"

	"golang.org/x/sys/windows"
)

var ffmpegCache struct {
	sync.Mutex
	at              time.Time
	ffmpeg, ffprobe string
}

func findFFmpeg() (string, string) {
	ffmpegCache.Lock()
	defer ffmpegCache.Unlock()
	if !ffmpegCache.at.IsZero() && time.Since(ffmpegCache.at) < 10*time.Minute {
		return ffmpegCache.ffmpeg, ffmpegCache.ffprobe
	}
	ffmpegCache.at = time.Now()
	exists := func(p string) bool {
		info, err := os.Stat(p)
		return err == nil && info.Mode().IsRegular()
	}
	pair := func(dir string, names ...string) (string, string) {
		probe := filepath.Join(dir, "ffprobe.exe")
		if !exists(probe) {
			return "", ""
		}
		for _, n := range names {
			if p := filepath.Join(dir, n); exists(p) {
				return p, probe
			}
		}
		return "", ""
	}
	programFiles := envOr("ProgramFiles", `C:\Program Files`)
	dirs := []string{filepath.Join(programFiles, "FeatheryOne", "ffmpeg"), filepath.Join(programFiles, "FeatheryOne", "ffmpeg", "bin")}
	if p, err := exec.LookPath("ffprobe.exe"); err == nil {
		dirs = append(dirs, filepath.Dir(p))
	}
	dirs = append(dirs, filepath.Join(programFiles, "WinGet", "Links"))
	for _, d := range dirs {
		if ff, fp := pair(d, "ffmpeg.exe"); ff != "" {
			ffmpegCache.ffmpeg, ffmpegCache.ffprobe = ff, fp
			return ff, fp
		}
	}
	type candidate struct {
		dir string
		at  time.Time
	}
	var medal []candidate
	for _, home := range profiles() {
		matches, _ := filepath.Glob(filepath.Join(home, `AppData\Local\Medal\recorder-*`))
		for _, m := range matches {
			if info, err := os.Stat(m); err == nil && info.IsDir() {
				medal = append(medal, candidate{m, info.ModTime()})
			}
		}
	}
	sort.Slice(medal, func(i, j int) bool { return medal[i].at.After(medal[j].at) })
	for _, c := range medal {
		if ff, fp := pair(c.dir, "ffmpeg.exe", "ffmpeg7.exe"); ff != "" {
			ffmpegCache.ffmpeg, ffmpegCache.ffprobe = ff, fp
			return ff, fp
		}
	}
	ffmpegCache.ffmpeg, ffmpegCache.ffprobe = "", ""
	return "", ""
}

func lowPriority(ctx context.Context, name string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, name, args...)
	cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true,
		CreationFlags: windows.BELOW_NORMAL_PRIORITY_CLASS | windows.CREATE_NO_WINDOW}
	return cmd
}

func (m *machine) medalDir() string {
	m.mu.Lock()
	if !m.medalAt.IsZero() && time.Since(m.medalAt) < 5*time.Minute {
		defer m.mu.Unlock()
		return m.medal
	}
	m.mu.Unlock()
	isDir := func(p string) bool {
		info, err := os.Stat(p)
		return err == nil && info.IsDir()
	}
	looksLikeMedal := func(p string) bool {
		return isDir(filepath.Join(p, "Clips")) && isDir(filepath.Join(p, "Thumbnails")) &&
			(isDir(filepath.Join(p, "Databases")) || isDir(filepath.Join(p, "Edits")))
	}
	found := ""
	var config struct {
		MedalDir string `json:"medal_dir"`
	}
	if raw, err := os.ReadFile(filepath.Join(linuxDir, "config.json")); err == nil && json.Unmarshal(raw, &config) == nil &&
		config.MedalDir != "" && isDir(filepath.Join(config.MedalDir, "Clips")) {
		found = config.MedalDir
	}
	if found == "" {
		var candidates []string
		if home := m.homeDir(); home != "" {
			candidates = append(candidates, filepath.Join(home, "Videos", "Medal"))
		}
		for _, v := range volumes() {
			entries, err := os.ReadDir(v.letter + `\`)
			if err != nil {
				continue
			}
			for _, e := range entries {
				if e.IsDir() {
					candidates = append(candidates, filepath.Join(v.letter+`\`, e.Name()))
				}
			}
		}
		for _, c := range candidates {
			if looksLikeMedal(c) {
				found = c
				break
			}
		}
	}
	m.mu.Lock()
	m.medal, m.medalAt = found, time.Now()
	m.mu.Unlock()
	return found
}
