package link

import "time"

type SystemOps interface {
	Versions() map[string]any
	Restart(name string) error
}

var restartLabels = map[string]string{"bluetooth": "Bluetooth", "rede": "the network", "tailscale": "Tailscale"}

var restartNotes = map[string]string{
	"bluetooth": "Wireless headphones and controllers disconnect for a few seconds.",
	"rede":      "The PC network drops for a few seconds; the app loses the connection and reconnects on its own.",
	"tailscale": "The PC Tailscale restarts; the app loses the connection for a few seconds and reconnects on its own.",
}

func (s *Server) AddSystem(sys SystemOps) {
	s.add("GET", "/v1/system/status", "read", false, func(*call) (any, error) {

		linux := map[string]any{"last_error": "handled by Linux"}
		dests := map[string]any{"disco": linux, "servidor": linux}
		return map[string]any{"schema": 1, "os": "windows", "time": s.Now().Format(time.RFC3339), "snapshots": nil,
			"backup": dests, "home_backup": dests, "auto_update": nil, "git": nil,
			"warnings": []string{"The PC is on Windows: backups, snapshots and system updates are handled by Linux."}}, nil
	})
	s.add("GET", "/v1/system/versions", "read", false, func(*call) (any, error) { return sys.Versions(), nil })
	s.add("GET", "/v1/system/update", "read", false, func(*call) (any, error) {
		return map[string]any{"state": "inactive", "running": false, "log": []string{}, "result": nil, "finished": nil}, nil
	})
	s.add("POST", "/v1/system/update/prepare", "power", false, func(*call) (any, error) {
		return nil, Fail(409, "linux_only", "App updates cover the Linux system only. Windows updates through Windows Update.")
	})
	s.add("POST", "/v1/system/snapshot/prepare", "control", false, func(*call) (any, error) {
		return nil, Fail(409, "linux_only", "Snapshots are handled by Timeshift on Linux. The PC is on Windows right now.")
	})
	s.add("POST", "/v1/system/restart/{name}/prepare", "power", false, func(c *call) (any, error) {
		name := c.params["name"]
		label, ok := restartLabels[name]
		if !ok {
			return nil, Fail(404, "not_found", "This service cannot be restarted from the app.")
		}
		return map[string]any{"nonce": s.Confirm.Prepare(c.device.ID, "restart:"+name), "expires_in": 30,
			"summary": []string{"Restart " + label + " on the PC.", restartNotes[name]}}, nil
	})
	s.add("POST", "/v1/system/restart/{name}/execute", "power", true, func(c *call) (any, error) {
		name := c.params["name"]
		if _, ok := restartLabels[name]; !ok {
			return nil, Fail(404, "not_found", "This service cannot be restarted from the app.")
		}
		body, err := c.body()
		if err != nil {
			return nil, err
		}
		nonce, _ := body["nonce"].(string)
		if err := s.Confirm.Consume(c.device.ID, "restart:"+name, nonce); err != nil {
			return nil, err
		}
		Log.Info("restart " + name + " requested by " + c.device.Name)
		if err := sys.Restart(name); err != nil {
			return nil, err
		}
		return accepted{}, nil
	})
}
