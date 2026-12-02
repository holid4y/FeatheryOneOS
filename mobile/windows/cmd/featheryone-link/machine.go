//go:build windows

package main

import (
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
	"time"
	"unsafe"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

var (
	kernel32                 = windows.NewLazySystemDLL("kernel32.dll")
	procGetSystemTimes       = kernel32.NewProc("GetSystemTimes")
	procGlobalMemoryStatusEx = kernel32.NewProc("GlobalMemoryStatusEx")
	wtsapi32                 = windows.NewLazySystemDLL("wtsapi32.dll")
	procWTSQuerySessionInfo  = wtsapi32.NewProc("WTSQuerySessionInformationW")
)

var knownGames = map[string]string{
	"rainbowsix.exe":                    "Rainbow Six Siege",
	"rainbowsix_be.exe":                 "Rainbow Six Siege",
	"rainbowsix_vulkan.exe":             "Rainbow Six Siege",
	"valorant-win64-shipping.exe":       "VALORANT",
	"cs2.exe":                           "Counter-Strike 2",
	"tf_win64.exe":                      "Team Fortress 2",
	"deadlock.exe":                      "Deadlock",
	"fortniteclient-win64-shipping.exe": "Fortnite",
	"r5apex.exe":                        "Apex Legends",
}

type machine struct {
	asService bool
	audio     *audioDevices
	gpu       *gpuReader

	afterNetwork func()

	mu        sync.Mutex
	cpuPrev   cpuTimes
	cpuAt     time.Time
	boot      *bootEntries
	gamesAt   time.Time
	extra     map[string]string
	home      string
	homeAt    time.Time
	blocked   *link.Blocklist
	blockedAt time.Time
	medal     string
	medalAt   time.Time
}

func newMachine(asService bool) *machine {
	return &machine{asService: asService, audio: &audioDevices{}, gpu: newGPUReader()}
}

func (m *machine) Snapshot() link.Status {
	st := link.Status{
		CPU:     link.CPU{Usage: m.cpuUsage()},
		GPU:     m.gpu.read(),
		Memory:  memory(),
		Disks:   disks(),
		Session: m.Session(),
		Game:    m.Game(),
		System:  systemInfo(),
	}
	locked := st.Session == link.SessionLocked
	st.Desktop.Locked = &locked
	if a, err := m.audio.state(); err == nil {
		st.Audio = link.AudioLevel{Volume: a.Volume, Muted: a.Muted, MicMuted: a.MicMuted}
	} else {
		st.Warnings = append(st.Warnings, "Could not read Windows audio.")
	}
	return st
}

type cpuTimes struct{ idle, kernel, user uint64 }

func readCPU() (cpuTimes, bool) {
	var idle, kernel, user windows.Filetime
	r, _, _ := procGetSystemTimes.Call(uintptr(unsafe.Pointer(&idle)), uintptr(unsafe.Pointer(&kernel)), uintptr(unsafe.Pointer(&user)))
	if r == 0 {
		return cpuTimes{}, false
	}
	ft := func(f windows.Filetime) uint64 { return uint64(f.HighDateTime)<<32 | uint64(f.LowDateTime) }
	return cpuTimes{ft(idle), ft(kernel), ft(user)}, true
}

func (m *machine) cpuUsage() *float64 {
	m.mu.Lock()
	prev, at := m.cpuPrev, m.cpuAt
	m.mu.Unlock()
	if time.Since(at) > 10*time.Second {
		var ok bool
		if prev, ok = readCPU(); !ok {
			return nil
		}
		time.Sleep(250 * time.Millisecond)
	}
	now, ok := readCPU()
	if !ok {
		return nil
	}
	m.mu.Lock()
	m.cpuPrev, m.cpuAt = now, time.Now()
	m.mu.Unlock()

	total := (now.kernel - prev.kernel) + (now.user - prev.user)
	if total == 0 {
		return nil
	}
	usage := float64(total-(now.idle-prev.idle)) / float64(total) * 100
	usage = float64(int(usage*10+0.5)) / 10
	return &usage
}

type memoryStatusEx struct {
	Length               uint32
	MemoryLoad           uint32
	TotalPhys            uint64
	AvailPhys            uint64
	TotalPageFile        uint64
	AvailPageFile        uint64
	TotalVirtual         uint64
	AvailVirtual         uint64
	AvailExtendedVirtual uint64
}

func memory() link.Memory {
	ms := memoryStatusEx{Length: uint32(unsafe.Sizeof(memoryStatusEx{}))}
	if r, _, _ := procGlobalMemoryStatusEx.Call(uintptr(unsafe.Pointer(&ms))); r == 0 {
		return link.Memory{}
	}
	return link.Memory{Total: ms.TotalPhys, Available: ms.AvailPhys, Used: ms.TotalPhys - ms.AvailPhys}
}

func systemInfo() link.System {
	info := link.System{Name: "Windows", Uptime: int64(windows.DurationSinceBoot().Seconds())}
	k, err := registry.OpenKey(registry.LOCAL_MACHINE, `SOFTWARE\Microsoft\Windows NT\CurrentVersion`, registry.QUERY_VALUE)
	if err != nil {
		return info
	}
	defer k.Close()
	product, _, _ := k.GetStringValue("ProductName")
	display, _, _ := k.GetStringValue("DisplayVersion")
	build, _, _ := k.GetStringValue("CurrentBuild")

	var number int
	fmt.Sscanf(build, "%d", &number)
	if number >= 22000 {
		product = strings.Replace(product, "Windows 10", "Windows 11", 1)
	}
	if product != "" {
		info.Name = product
	}
	info.Version = build
	if display != "" {
		info.Version = display + " (" + build + ")"
	}
	return info
}

func (m *machine) Session() string {
	id := windows.WTSGetActiveConsoleSessionId()
	if id == 0xFFFFFFFF {
		return link.SessionLogin
	}
	if user, ok := wtsQuery(id, 5); !ok || windows.UTF16PtrToString((*uint16)(unsafe.Pointer(&user[0]))) == "" {
		return link.SessionLogin
	}
	info, ok := wtsQuery(id, 25)
	if !ok || len(info) < 20 {
		return link.SessionActive
	}

	if flags := *(*int32)(unsafe.Pointer(&info[16])); flags == 0 {
		return link.SessionLocked
	}
	return link.SessionActive
}

func wtsQuery(session uint32, class uint32) ([]byte, bool) {
	var buf *byte
	var size uint32
	r, _, _ := procWTSQuerySessionInfo.Call(0, uintptr(session), uintptr(class), uintptr(unsafe.Pointer(&buf)), uintptr(unsafe.Pointer(&size)))
	if r == 0 || buf == nil || size == 0 {
		return nil, false
	}
	defer windows.WTSFreeMemory(uintptr(unsafe.Pointer(buf)))
	out := make([]byte, size)
	copy(out, unsafe.Slice(buf, size))
	return out, true
}

func (m *machine) games() map[string]string {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.extra == nil || time.Since(m.gamesAt) > time.Minute {
		m.gamesAt = time.Now()
		m.extra = map[string]string{}
		if raw, err := os.ReadFile(filepath.Join(linuxDir, "games.json")); err == nil {
			var extra map[string]string
			if json.Unmarshal(raw, &extra) == nil {
				for exe, title := range extra {
					m.extra[strings.ToLower(exe)] = title
				}
			}
		}
	}
	return m.extra
}

func (m *machine) Game() *link.Game {
	snap, err := windows.CreateToolhelp32Snapshot(windows.TH32CS_SNAPPROCESS, 0)
	if err != nil {
		return nil
	}
	defer windows.CloseHandle(snap)
	extra := m.games()
	entry := windows.ProcessEntry32{Size: uint32(unsafe.Sizeof(windows.ProcessEntry32{}))}
	for err = windows.Process32First(snap, &entry); err == nil; err = windows.Process32Next(snap, &entry) {
		exe := windows.UTF16ToString(entry.ExeFile[:])
		key := strings.ToLower(exe)
		if title, ok := extra[key]; ok {
			return &link.Game{Title: title, Class: exe}
		}
		if title, ok := knownGames[key]; ok {
			return &link.Game{Title: title, Class: exe}
		}
	}
	return nil
}

func (m *machine) Audio() (link.AudioState, error) { return m.audio.state() }
func (m *machine) SetVolume(level int) error       { return m.audio.setVolume(level) }
func (m *machine) SetMute(muted bool) error        { return m.audio.setMute(muted) }
func (m *machine) SetOutput(id string) error       { return m.audio.setOutput(id) }
func (m *machine) SetMic(muted bool) error         { return m.audio.setMic(muted) }

func (m *machine) Lock() error {
	switch m.Session() {
	case link.SessionLogin:
		return link.Fail(409, "conflict", "Nobody is signed in to Windows yet.")
	case link.SessionLocked:
		return nil
	}
	return m.runAsUser(`"`+system32("rundll32.exe")+`" user32.dll,LockWorkStation`, 0)
}

func system32(exe string) string {
	return filepath.Join(envOr("SystemRoot", `C:\Windows`), "System32", exe)
}

func (m *machine) runAsUser(cmdline string, wait time.Duration) error {
	if !m.asService {
		cmd := exec.Command("cmd", "/c", cmdline)
		cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
		if wait > 0 {
			return cmd.Run()
		}
		return cmd.Start()
	}
	var token windows.Token
	if err := windows.WTSQueryUserToken(windows.WTSGetActiveConsoleSessionId(), &token); err != nil {
		return link.Fail(409, "conflict", "Nobody is signed in to Windows yet.")
	}
	defer token.Close()
	var env *uint16
	if err := windows.CreateEnvironmentBlock(&env, token, false); err != nil {
		return err
	}
	defer windows.DestroyEnvironmentBlock(env)
	si := windows.StartupInfo{Desktop: windows.StringToUTF16Ptr(`winsta0\default`),
		Flags: windows.STARTF_USESHOWWINDOW, ShowWindow: windows.SW_HIDE}
	si.Cb = uint32(unsafe.Sizeof(si))
	var pi windows.ProcessInformation
	line := windows.StringToUTF16Ptr(cmdline)
	err := windows.CreateProcessAsUser(token, nil, line, nil, nil, false,
		windows.CREATE_UNICODE_ENVIRONMENT|windows.CREATE_NO_WINDOW, env, nil, &si, &pi)
	if err != nil {
		return fmt.Errorf("open in the user session: %w", err)
	}
	defer windows.CloseHandle(pi.Thread)
	defer windows.CloseHandle(pi.Process)
	if wait > 0 {
		windows.WaitForSingleObject(pi.Process, uint32(wait.Milliseconds()))
	}
	return nil
}

type bootEntries struct {
	at    time.Time
	linux string
}

var (
	guidLine   = regexp.MustCompile(`^\S+\s+(\{[0-9a-fA-F-]{36}\})\s*$`)
	fedoraLine = regexp.MustCompile(`\s(Fedora|Nobara)\s*$`)
)

func (m *machine) linuxEntry() string {
	m.mu.Lock()
	defer m.mu.Unlock()
	if m.boot != nil && time.Since(m.boot.at) < 10*time.Minute {
		return m.boot.linux
	}
	cmd := exec.Command(system32("bcdedit.exe"), "/enum", "firmware")
	cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
	out, err := cmd.Output()
	entry := ""
	if err == nil {
		current := ""
		for _, line := range strings.Split(strings.ReplaceAll(string(out), "\r", ""), "\n") {
			if g := guidLine.FindStringSubmatch(line); g != nil {
				current = g[1]
			} else if fedoraLine.MatchString(line) && current != "" {
				entry = current
				break
			}
		}
	}
	m.boot = &bootEntries{at: time.Now(), linux: entry}
	return entry
}

func (m *machine) CanBoot(target string) bool {
	return target == "linux" && m.linuxEntry() != ""
}

func bcdedit(args ...string) error {
	cmd := exec.Command(system32("bcdedit.exe"), args...)
	cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
	if out, err := cmd.CombinedOutput(); err != nil {
		return fmt.Errorf("bcdedit: %v: %s", err, strings.TrimSpace(string(out)))
	}
	return nil
}

func (m *machine) Power(action string) error {
	var next string
	switch action {
	case "linux":
		next = m.linuxEntry()
		if next == "" {
			return link.Fail(409, "conflict", "Could not find Linux in the PC boot list.")
		}
	case "reboot":
		next = "{bootmgr}"
	}
	if next != "" {
		if err := bcdedit("/set", "{fwbootmgr}", "bootsequence", next); err != nil {
			link.Log.Error(err.Error())
			return link.Fail(503, "unavailable", "Windows did not accept the next boot change.")
		}
	}
	go func() {
		time.Sleep(time.Second)
		if action == "linux" && m.Session() != link.SessionLogin {
			script := filepath.Join(programData, "OsSwitch", "discord-vc.ps1")
			if _, err := os.Stat(script); err == nil {
				m.runAsUser(`powershell.exe -NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File "`+script+`" save`, 30*time.Second)
			}
		}
		flag := "/r"
		if action == "poweroff" {
			flag = "/s"
		}
		cmd := exec.Command(system32("shutdown.exe"), flag, "/t", "0")
		cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
		if out, err := cmd.CombinedOutput(); err != nil {
			link.Log.Error("shutdown " + flag + ": " + err.Error() + ": " + strings.TrimSpace(string(out)))
		}
	}()
	return nil
}
