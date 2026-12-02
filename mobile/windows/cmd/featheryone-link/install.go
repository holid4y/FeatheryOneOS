//go:build windows

package main

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/svc"
	"golang.org/x/sys/windows/svc/mgr"
)

const firewallRule = "FeatheryOne Link"

func install() error {
	self, err := os.Executable()
	if err != nil {
		return err
	}
	m, err := mgr.Connect()
	if err != nil {
		return fmt.Errorf("must run as administrator: %w", err)
	}
	defer m.Disconnect()

	s, err := m.OpenService(serviceName)
	if err == nil {
		stop(s)
	}
	if !strings.EqualFold(filepath.Clean(self), filepath.Clean(installed)) {
		if err := copyFile(self, installed); err != nil {
			if s != nil {
				s.Close()
			}
			return fmt.Errorf("copy to %s: %w", installed, err)
		}
	}
	config := mgr.Config{
		DisplayName:  "FeatheryOne Link",
		Description:  "Serves the FeatheryOne phone app over the tailnet: status, audio, files, clips and power.",
		StartType:    mgr.StartAutomatic,
		ErrorControl: mgr.ErrorNormal,
	}
	if s == nil {
		s, err = m.CreateService(serviceName, installed, config)
		if err != nil {
			return fmt.Errorf("create the service: %w", err)
		}
	} else {
		current, err := s.Config()
		if err != nil {
			s.Close()
			return err
		}
		current.BinaryPathName = `"` + installed + `"`
		current.DisplayName, current.Description, current.StartType = config.DisplayName, config.Description, config.StartType
		if err := s.UpdateConfig(current); err != nil {
			s.Close()
			return fmt.Errorf("update the service: %w", err)
		}
	}
	defer s.Close()
	restart := []mgr.RecoveryAction{{Type: mgr.ServiceRestart, Delay: 5 * time.Second},
		{Type: mgr.ServiceRestart, Delay: 30 * time.Second}, {Type: mgr.ServiceRestart, Delay: 2 * time.Minute}}
	if err := s.SetRecoveryActions(restart, 86400); err != nil {
		return fmt.Errorf("service recovery: %w", err)
	}

	if ips := (&link.TailscaleCLI{Path: tailscale}).LocalAddrs(); len(ips) > 0 {
		if err := firewall(ips); err != nil {
			return err
		}
	}
	if err := s.Start(); err != nil {
		return fmt.Errorf("start the service: %w", err)
	}
	fmt.Println("featheryone-link", version, "installed and running.")
	return nil
}

func uninstall() error {
	m, err := mgr.Connect()
	if err != nil {
		return fmt.Errorf("must run as administrator: %w", err)
	}
	defer m.Disconnect()
	if s, err := m.OpenService(serviceName); err == nil {
		stop(s)
		err = s.Delete()
		s.Close()
		if err != nil {
			return fmt.Errorf("remove the service: %w", err)
		}
	}
	netsh("delete", "rule", "name="+firewallRule)
	fmt.Println("Service and firewall rule removed. The files in", filepath.Dir(installed), "can be deleted.")
	return nil
}

func stop(s *mgr.Service) {
	st, err := s.Control(svc.Stop)
	if err != nil {
		return
	}
	for i := 0; i < 50 && st.State != svc.Stopped; i++ {
		time.Sleep(100 * time.Millisecond)
		if st, err = s.Query(); err != nil {
			return
		}
	}
}

func firewall(ips []string) error {
	netsh("delete", "rule", "name="+firewallRule)
	out, err := netsh("add", "rule", "name="+firewallRule, "dir=in", "action=allow", "protocol=TCP",
		fmt.Sprintf("localport=%d", port), "localip="+strings.Join(ips, ","),
		"program="+installed, "profile=any", "enable=yes")
	if err != nil {
		return fmt.Errorf("firewall rule: %v: %s", err, strings.TrimSpace(out))
	}
	return nil
}

func netsh(args ...string) (string, error) {
	cmd := exec.Command("netsh", append([]string{"advfirewall", "firewall"}, args...)...)
	cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
	out, err := cmd.CombinedOutput()
	return string(out), err
}

func copyFile(from, to string) error {
	if err := os.MkdirAll(filepath.Dir(to), 0o755); err != nil {
		return err
	}
	src, err := os.Open(from)
	if err != nil {
		return err
	}
	defer src.Close()
	tmp := to + ".new"
	dst, err := os.Create(tmp)
	if err != nil {
		return err
	}
	if _, err := io.Copy(dst, src); err != nil {
		dst.Close()
		os.Remove(tmp)
		return err
	}
	if err := dst.Close(); err != nil {
		return err
	}

	if err := os.Rename(tmp, to); err != nil {
		os.Remove(tmp)
		if errors.Is(err, os.ErrPermission) {
			return fmt.Errorf("the old executable is still in use: %w", err)
		}
		return err
	}
	return nil
}
