package link

import (
	"bytes"
	"context"
	"encoding/json"
	"net"
	"os/exec"
	"sort"
	"strings"
	"sync"
	"time"
)

type Peer struct {
	Node string
	Name string
	User int64
	OS   string
}

type Connection struct {
	Direct bool    `json:"direct"`
	Relay  *string `json:"relay"`
}

type Tailnet interface {
	Whois(ip, port string) (*Peer, error)
	Owner() (int64, error)
	HostNames() (map[string]bool, error)
	Connection(node string) *Connection
}

type TailscaleCLI struct {
	Path string

	mu     sync.Mutex
	whois  map[string]cachedPeer
	status *cachedStatus
}

type cachedPeer struct {
	peer *Peer
	at   time.Time
}

type cachedStatus struct {
	value tsStatus
	at    time.Time
}

type tsStatus struct {
	Self struct {
		UserID       int64    `json:"UserID"`
		TailscaleIPs []string `json:"TailscaleIPs"`
		DNSName      string   `json:"DNSName"`
		HostName     string   `json:"HostName"`
	} `json:"Self"`
	Peer map[string]struct {
		ID      string `json:"ID"`
		CurAddr string `json:"CurAddr"`
		Relay   string `json:"Relay"`
	} `json:"Peer"`
}

func (t *TailscaleCLI) run(args ...string) ([]byte, []byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, t.Path, args...)
	hideWindow(cmd)
	var out, errOut bytes.Buffer
	cmd.Stdout, cmd.Stderr = &out, &errOut
	err := cmd.Run()
	return out.Bytes(), errOut.Bytes(), err
}

func (t *TailscaleCLI) Whois(ip, port string) (*Peer, error) {
	t.mu.Lock()
	if hit, ok := t.whois[ip]; ok && time.Since(hit.at) < time.Minute {
		t.mu.Unlock()
		return hit.peer, nil
	}
	t.mu.Unlock()
	out, errOut, err := t.run("whois", "--json", ip+":"+port)
	var peer *Peer
	if err != nil {
		msg := strings.ToLower(string(errOut) + string(out))
		if !strings.Contains(msg, "no match") && !strings.Contains(msg, "not found") {
			return nil, Fail(503, "unavailable", "The PC Tailscale did not respond.")
		}
	} else {
		peer, err = parseWhois(out)
		if err != nil {
			return nil, Fail(503, "unavailable", "The PC Tailscale sent an odd response.")
		}
	}
	t.mu.Lock()
	if t.whois == nil || len(t.whois) > 256 {
		t.whois = map[string]cachedPeer{}
	}
	t.whois[ip] = cachedPeer{peer, time.Now()}
	t.mu.Unlock()
	return peer, nil
}

func parseWhois(raw []byte) (*Peer, error) {
	var who struct {
		Node struct {
			StableID string `json:"StableID"`
			Name     string `json:"Name"`
			Hostinfo struct {
				OS string `json:"OS"`
			} `json:"Hostinfo"`
		} `json:"Node"`
		UserProfile struct {
			ID int64 `json:"ID"`
		} `json:"UserProfile"`
	}
	if err := json.Unmarshal(raw, &who); err != nil {
		return nil, err
	}
	if who.Node.StableID == "" {
		return nil, nil
	}
	return &Peer{Node: who.Node.StableID, Name: strings.SplitN(who.Node.Name, ".", 2)[0],
		User: who.UserProfile.ID, OS: who.Node.Hostinfo.OS}, nil
}

func (t *TailscaleCLI) statusJSON() (tsStatus, error) {
	t.mu.Lock()
	if t.status != nil && time.Since(t.status.at) < 10*time.Second {
		defer t.mu.Unlock()
		return t.status.value, nil
	}
	t.mu.Unlock()
	out, _, err := t.run("status", "--json")
	var st tsStatus
	if err == nil {
		err = json.Unmarshal(out, &st)
	}
	if err != nil || st.Self.UserID == 0 {
		return tsStatus{}, Fail(503, "unavailable", "The PC Tailscale did not respond.")
	}
	t.mu.Lock()
	t.status = &cachedStatus{st, time.Now()}
	t.mu.Unlock()
	return st, nil
}

func (t *TailscaleCLI) LocalAddrs() []string {
	st, err := t.statusJSON()
	if err != nil {
		return nil
	}
	ifaces, err := net.InterfaceAddrs()
	if err != nil {
		return nil
	}
	present := map[string]bool{}
	for _, a := range ifaces {
		if n, ok := a.(*net.IPNet); ok {
			present[n.IP.String()] = true
		}
	}
	var found []string
	for _, ip := range st.Self.TailscaleIPs {
		if parsed := net.ParseIP(ip); parsed != nil && present[parsed.String()] {
			found = append(found, parsed.String())
		}
	}
	sort.Strings(found)
	return found
}

func (t *TailscaleCLI) Owner() (int64, error) {
	st, err := t.statusJSON()
	return st.Self.UserID, err
}

func (t *TailscaleCLI) HostNames() (map[string]bool, error) {
	st, err := t.statusJSON()
	if err != nil {
		return nil, err
	}
	names := map[string]bool{}
	for _, ip := range st.Self.TailscaleIPs {
		names[ip] = true
	}
	if st.Self.DNSName != "" {
		names[strings.TrimSuffix(st.Self.DNSName, ".")] = true
		names[strings.SplitN(st.Self.DNSName, ".", 2)[0]] = true
	}
	if st.Self.HostName != "" {
		names[strings.ToLower(st.Self.HostName)] = true
	}
	return names, nil
}

func (t *TailscaleCLI) Connection(node string) *Connection {
	st, err := t.statusJSON()
	if err != nil {
		return nil
	}
	for _, p := range st.Peer {
		if p.ID == node {
			c := &Connection{Direct: p.CurAddr != ""}
			if !c.Direct && p.Relay != "" {
				relay := p.Relay
				c.Relay = &relay
			}
			return c
		}
	}
	return nil
}
