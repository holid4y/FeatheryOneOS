//go:build windows

package main

import (
	"fmt"
	"os/exec"
	"strings"
	"time"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

func (m *machine) Versions() map[string]any {
	info := systemInfo()
	out := map[string]any{"system": info.Name, "kernel": nil, "hyprland": nil, "quickshell": nil, "mesa": nil, "secure_boot": nil}
	if k, err := registry.OpenKey(registry.LOCAL_MACHINE, `SOFTWARE\Microsoft\Windows NT\CurrentVersion`, registry.QUERY_VALUE); err == nil {
		display, _, _ := k.GetStringValue("DisplayVersion")
		build, _, _ := k.GetStringValue("CurrentBuild")
		ubr, _, ubrErr := k.GetIntegerValue("UBR")
		k.Close()
		if display != "" {
			out["system"] = info.Name + " " + display
		}
		if build != "" {
			kernel := "NT 10.0." + build
			if ubrErr == nil {
				kernel += fmt.Sprintf(".%d", ubr)
			}
			out["kernel"] = kernel
		}
	}
	if k, err := registry.OpenKey(registry.LOCAL_MACHINE, `SYSTEM\CurrentControlSet\Control\SecureBoot\State`, registry.QUERY_VALUE); err == nil {
		if v, _, err := k.GetIntegerValue("UEFISecureBootEnabled"); err == nil {
			out["secure_boot"] = v == 1
		}
		k.Close()
	}
	return out
}

var restartScripts = map[string]string{

	"bluetooth": `Restart-Service -Name bthserv -Force -ErrorAction Stop`,
	"rede":      `Get-NetAdapter -Physical | Where-Object Status -eq 'Up' | Restart-NetAdapter -Confirm:$false -ErrorAction Stop`,
	"tailscale": `Restart-Service -Name Tailscale -Force -ErrorAction Stop`,
}

func (m *machine) Restart(name string) error {
	script, ok := restartScripts[name]
	if !ok {
		return link.Fail(404, "not_found", "This service cannot be restarted from the app.")
	}
	if name == "bluetooth" {
		if out, err := powershell(`(Get-Service -Name bthserv -ErrorAction SilentlyContinue) -ne $null`, 15*time.Second); err != nil || !strings.Contains(out, "True") {
			return link.Fail(409, "conflict", "This Windows has no Bluetooth service.")
		}
	}
	go func() {
		time.Sleep(500 * time.Millisecond)
		if out, err := powershell(script, 90*time.Second); err != nil {
			link.Log.Error("restart " + name + ": " + err.Error() + ": " + strings.TrimSpace(out))
		} else {
			link.Log.Info(name + " restarted")
		}
		if (name == "rede" || name == "tailscale") && m.afterNetwork != nil {
			time.Sleep(3 * time.Second)
			m.afterNetwork()
		}
	}()
	return nil
}

func powershell(script string, timeout time.Duration) (string, error) {
	cmd := exec.Command(system32(`WindowsPowerShell\v1.0\powershell.exe`), "-NoProfile", "-NonInteractive",
		"-ExecutionPolicy", "Bypass", "-Command", script)
	cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true, CreationFlags: windows.CREATE_NO_WINDOW}
	done := make(chan struct{})
	var out []byte
	var err error
	go func() {
		out, err = cmd.CombinedOutput()
		close(done)
	}()
	select {
	case <-done:
		return string(out), err
	case <-time.After(timeout):
		if cmd.Process != nil {
			cmd.Process.Kill()
		}
		<-done
		return string(out), fmt.Errorf("timed out")
	}
}
