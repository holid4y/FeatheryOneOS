//go:build windows

package main

import (
	"encoding/json"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"syscall"
	"time"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

var profileBlocked = []string{
	`.ssh`, `.gnupg`, `.aws`, `.azure`, `.kube`, `.docker`, `.config\gh`, `.config\rclone`,
	`AppData\Local\Google\Chrome\User Data`, `AppData\Local\Microsoft\Edge\User Data`,
	`AppData\Local\BraveSoftware`, `AppData\Local\Vivaldi\User Data`, `AppData\Roaming\Opera Software`,
	`AppData\Roaming\Mozilla`, `AppData\Local\Mozilla`, `AppData\Roaming\helium`,
	`AppData\Roaming\discord`, `AppData\Roaming\discordcanary`, `AppData\Roaming\discordptb`,
	`AppData\Roaming\Equicord`, `AppData\Roaming\Vencord`, `AppData\Roaming\Telegram Desktop`,
	`AppData\Roaming\Signal`, `AppData\Roaming\Medal`, `AppData\Roaming\Code`, `AppData\Roaming\GitHub CLI`,
	`AppData\Roaming\rclone`, `AppData\Roaming\FileZilla`, `AppData\Roaming\RustDesk`, `AppData\Roaming\AnyDesk`,
	`AppData\Roaming\Bitwarden`, `AppData\Roaming\KeePassXC`, `AppData\Local\Riot Games`,
	`AppData\Local\Packages`, `AppData\Local\Microsoft\Credentials`, `AppData\Roaming\Microsoft\Credentials`,
	`AppData\Roaming\Microsoft\Protect`, `AppData\Roaming\Microsoft\Crypto`, `AppData\Local\Microsoft\Vault`,
	`AppData\Roaming\Microsoft\Vault`, `AppData\Roaming\Microsoft\SystemCertificates`,
	`Documents\FeatheryOne\private`,
}

var systemBlocked = []string{
	`Windows\System32\config`, `Windows\ServiceProfiles`, `Windows\System32\Microsoft\Protect`, `Windows\Panther`,
	`ProgramData\OsSwitch\featheryone`, `ProgramData\FeatheryOne`, `ProgramData\Tailscale`,
	`ProgramData\Microsoft\Crypto`, `Program Files (x86)\Steam\config`, `System Volume Information`, `$Recycle.Bin`,
}

var blockedNames = []string{"*.kdbx", ".netrc", ".git-credentials", ".npmrc", ".pypirc", "id_rsa*", "id_ed25519*",
	"id_ecdsa*", "*credentials*.json", "oauth_creds.json", "*.token", "ntuser.dat*", "usrclass.dat*",
	"system volume information", "$recycle.bin"}

func profiles() []string {
	k, err := registry.OpenKey(registry.LOCAL_MACHINE, `SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList`,
		registry.ENUMERATE_SUB_KEYS)
	if err != nil {
		return nil
	}
	defer k.Close()
	sids, _ := k.ReadSubKeyNames(-1)
	var out []string
	for _, sid := range sids {
		if !strings.HasPrefix(sid, "S-1-5-21-") || strings.HasSuffix(sid, ".bak") {
			continue
		}
		sk, err := registry.OpenKey(k, sid, registry.QUERY_VALUE)
		if err != nil {
			continue
		}
		path, _, err := sk.GetStringValue("ProfileImagePath")
		sk.Close()
		if err != nil {
			continue
		}
		if expanded, err := registry.ExpandString(path); err == nil {
			path = expanded
		}
		if info, err := os.Stat(path); err == nil && info.IsDir() {
			out = append(out, path)
		}
	}
	return out
}

func (m *machine) homeDir() string {
	m.mu.Lock()
	if m.home != "" && time.Since(m.homeAt) < time.Minute {
		defer m.mu.Unlock()
		return m.home
	}
	m.mu.Unlock()
	home := ""
	var token windows.Token
	if windows.WTSQueryUserToken(windows.WTSGetActiveConsoleSessionId(), &token) == nil {
		home, _ = token.GetUserProfileDirectory()
		token.Close()
	}
	if home == "" && !m.asService {
		home, _ = os.UserHomeDir()
	}
	if home == "" {
		var newest time.Time
		for _, p := range profiles() {
			if info, err := os.Stat(filepath.Join(p, "NTUSER.DAT")); err == nil && info.ModTime().After(newest) {
				home, newest = p, info.ModTime()
			}
		}
	}
	m.mu.Lock()
	m.home, m.homeAt = home, time.Now()
	m.mu.Unlock()
	return home
}

func (m *machine) blocklist() *link.Blocklist {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.blocked != nil && time.Since(m.blockedAt) < 10*time.Minute {
		return m.blocked
	}
	b := &link.Blocklist{Names: blockedNames}
	drive := envOr("SystemDrive", "C:") + `\`
	for _, p := range systemBlocked {
		b.Dirs = append(b.Dirs, filepath.Join(drive, p))
	}
	for _, v := range volumes() {
		b.Dirs = append(b.Dirs, filepath.Join(v.letter+`\`, "System Volume Information"), filepath.Join(v.letter+`\`, "$RECYCLE.BIN"))
	}
	extra := localBlocked()
	for _, home := range profiles() {
		for _, p := range append(append([]string{}, profileBlocked...), extra...) {
			b.Dirs = append(b.Dirs, filepath.Join(home, p))
		}
	}
	m.blocked, m.blockedAt = b, time.Now()
	return b
}

func localBlocked() []string {
	var config struct {
		FilesBlocked []string `json:"files_blocked"`
	}
	raw, err := os.ReadFile(filepath.Join(linuxDir, "config.json"))
	if err != nil || json.Unmarshal(raw, &config) != nil {
		return nil
	}
	var out []string
	for _, p := range config.FilesBlocked {
		p = filepath.Clean(strings.ReplaceAll(p, "/", `\`))
		if p == "." || p == ".." || strings.HasPrefix(p, `..\`) || filepath.IsAbs(p) || filepath.VolumeName(p) != "" {
			continue
		}
		out = append(out, p)
	}
	return out
}

func (m *machine) fileRoots() []link.Root {
	var roots []link.Root
	if home := m.homeDir(); home != "" {
		roots = append(roots, link.Root{ID: "home", Label: "Home", Path: home, Writable: true})
	}

	for _, v := range volumes() {
		roots = append(roots, link.Root{ID: v.letter, Label: v.label, Path: v.letter + `\`, Writable: !v.system})
	}
	return roots
}

func diskSpace(path string) (uint64, uint64, bool) {
	p, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return 0, 0, false
	}
	var free, total, totalFree uint64
	if windows.GetDiskFreeSpaceEx(p, &free, &total, &totalFree) != nil {
		return 0, 0, false
	}
	return free, total, true
}

func hiddenFile(_ string, info fs.FileInfo) bool {
	if d, ok := info.Sys().(*syscall.Win32FileAttributeData); ok {
		return d.FileAttributes&(windows.FILE_ATTRIBUTE_HIDDEN|windows.FILE_ATTRIBUTE_SYSTEM) != 0
	}
	return false
}

func realPath(path string) (string, error) {
	p, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return "", err
	}
	h, err := windows.CreateFile(p, 0, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE|windows.FILE_SHARE_DELETE,
		nil, windows.OPEN_EXISTING, windows.FILE_FLAG_BACKUP_SEMANTICS, 0)
	if err != nil {
		return "", err
	}
	defer windows.CloseHandle(h)
	buf := make([]uint16, 512)
	for {
		n, err := windows.GetFinalPathNameByHandle(h, &buf[0], uint32(len(buf)), 0)
		if err != nil {
			return "", err
		}
		if int(n) < len(buf) {
			s := windows.UTF16ToString(buf[:n])
			if strings.HasPrefix(s, `\\?\UNC\`) {
				return `\\` + s[8:], nil
			}
			return strings.TrimPrefix(s, `\\?\`), nil
		}
		buf = make([]uint16, n+1)
	}
}

func (m *machine) recentFiles() []link.RecentEntry {
	home := m.homeDir()
	if home == "" {
		return nil
	}
	dir := filepath.Join(home, `AppData\Roaming\Microsoft\Windows\Recent`)
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	type lnk struct {
		path string
		at   time.Time
	}
	var links []lnk
	for _, e := range entries {
		if !strings.EqualFold(filepath.Ext(e.Name()), ".lnk") {
			continue
		}
		if info, err := e.Info(); err == nil {
			links = append(links, lnk{filepath.Join(dir, e.Name()), info.ModTime()})
		}
	}
	sort.Slice(links, func(i, j int) bool { return links[i].at.After(links[j].at) })
	var out []link.RecentEntry
	for _, l := range links[:min(len(links), 150)] {
		data, err := os.ReadFile(l.path)
		if err != nil || len(data) > 1<<20 {
			continue
		}
		if target := link.ShellLinkTarget(data); target != "" {
			out = append(out, link.RecentEntry{Path: target, When: l.at})
		}
	}
	return out
}

func (m *machine) fileSystem() link.FS {
	return link.FS{
		Roots:   m.fileRoots,
		Space:   diskSpace,
		Hidden:  hiddenFile,
		Real:    realPath,
		Blocked: m.blocklist,
		Trash:   m.trash,
		Recent:  m.recentFiles,
	}
}
