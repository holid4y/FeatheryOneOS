//go:build windows

package main

import (
	"context"
	"encoding/json"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
	"time"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows/svc"
)

var version = "1.0.0"

const (
	serviceName = "FeatheryOneLink"
	port        = 47800
)

var (
	programData = envOr("ProgramData", `C:\ProgramData`)

	linuxDir  = filepath.Join(programData, "OsSwitch", "featheryone")
	stateDir  = filepath.Join(programData, "FeatheryOne")
	installed = filepath.Join(envOr("ProgramFiles", `C:\Program Files`), "FeatheryOne", "featheryone-link.exe")
	tailscale = filepath.Join(envOr("ProgramFiles", `C:\Program Files`), "Tailscale", "tailscale.exe")
)

func envOr(key, fallback string) string {
	if v := os.Getenv(key); v != "" {
		return v
	}
	return fallback
}

func main() {
	if service, err := svc.IsWindowsService(); err == nil && service {
		os.MkdirAll(stateDir, 0o755)
		link.Log.ToFile(filepath.Join(stateDir, "link.log"))
		if err := svc.Run(serviceName, handler{}); err != nil {
			link.Log.Error("service: " + err.Error())
		}
		return
	}
	cmd := ""
	if len(os.Args) > 1 {
		cmd = os.Args[1]
	}
	var err error
	switch cmd {
	case "install":
		err = install()
	case "uninstall":
		err = uninstall()
	case "run":
		ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
		defer stop()
		serve(ctx, false)
	case "status":
		m := newMachine(false)
		audio, audioErr := m.Audio()
		out := map[string]any{"status": m.Snapshot(), "audio": audio, "linux_boot_entry": m.linuxEntry()}
		if audioErr != nil {
			out["audio_error"] = audioErr.Error()
		}
		enc := json.NewEncoder(os.Stdout)
		enc.SetIndent("", "  ")
		err = enc.Encode(out)
	case "trash":

		err = trashHelper()
	case "sensors":

		for _, s := range (&adlReader{}).read() {
			fmt.Println(s.name)
			for i := 0; i < pmlogMaxSensors; i++ {
				if v, ok := s.raw[i]; ok {
					fmt.Printf("  %3d = %d\n", i, v)
				}
			}
		}
	case "version":
		fmt.Println(version)
	default:
		fmt.Fprintln(os.Stderr, "usage: featheryone-link.exe install | uninstall | run | status | sensors | version")
		os.Exit(2)
	}
	if err != nil {
		fmt.Fprintln(os.Stderr, "featheryone-link:", err)
		os.Exit(1)
	}
}

func serve(ctx context.Context, asService bool) {
	link.Log.Info("featheryone-link " + version + " on Windows")
	machine := newMachine(asService)
	ts := &link.TailscaleCLI{Path: tailscale}
	server := link.NewServer(ts, link.NewDevices(filepath.Join(linuxDir, "devices.json")), machine, time.Now)
	media := &link.Media{Find: findFFmpeg, Command: lowPriority}
	thumbs := link.NewThumbs(filepath.Join(stateDir, "thumbs"), media)
	server.AddFiles(&link.Files{FS: machine.fileSystem(), Thumbs: thumbs, Media: media, Now: time.Now})
	server.AddClips(link.NewClips(machine.medalDir, media, thumbs, filepath.Join(stateDir, "clips.json")))
	server.AddSystem(machine)
	listeners := &link.Listeners{Port: port, Handler: server, Addrs: ts.LocalAddrs}
	machine.afterNetwork = listeners.Reset
	if asService {

		listeners.Changed = func(ips []string) {
			if err := firewall(ips); err != nil {
				link.Log.Error(err.Error())
			}
		}
	}
	listeners.Run(ctx)
}

type handler struct{}

func (handler) Execute(_ []string, requests <-chan svc.ChangeRequest, status chan<- svc.Status) (bool, uint32) {
	status <- svc.Status{State: svc.StartPending}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() {
		serve(ctx, true)
		close(done)
	}()
	status <- svc.Status{State: svc.Running, Accepts: svc.AcceptStop | svc.AcceptShutdown}
	for req := range requests {
		switch req.Cmd {
		case svc.Interrogate:
			status <- req.CurrentStatus
		case svc.Stop, svc.Shutdown:
			status <- svc.Status{State: svc.StopPending}
			cancel()
			select {
			case <-done:
			case <-time.After(5 * time.Second):
			}
			return false, 0
		}
	}
	cancel()
	return false, 0
}
