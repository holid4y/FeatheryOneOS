package link

import (
	"context"
	"net"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"
)

type Listeners struct {
	Port    int
	Handler http.Handler
	Addrs   func() []string
	Changed func([]string)

	mu       sync.Mutex
	servers  map[string]*http.Server
	notified string
}

func (l *Listeners) Run(ctx context.Context) {
	l.servers = map[string]*http.Server{}
	tick := time.NewTicker(10 * time.Second)
	defer tick.Stop()
	for {
		l.reconcile()
		select {
		case <-ctx.Done():
			l.mu.Lock()
			for _, s := range l.servers {
				s.Close()
			}
			l.mu.Unlock()
			return
		case <-tick.C:
		}
	}
}

func (l *Listeners) reconcile() {
	ips := l.Addrs()
	want := map[string]bool{}
	for _, ip := range ips {
		want[net.JoinHostPort(ip, strconv.Itoa(l.Port))] = true
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if key := strings.Join(ips, ","); len(ips) > 0 && key != l.notified && l.Changed != nil {
		l.notified = key
		l.Changed(ips)
	}
	for addr, s := range l.servers {
		if !want[addr] {
			s.Close()
			delete(l.servers, addr)
			Log.Info("stopped listening on " + addr)
		}
	}
	for addr := range want {
		if _, ok := l.servers[addr]; ok {
			continue
		}
		ln, err := net.Listen("tcp", addr)
		if err != nil {
			Log.Warn("could not listen on " + addr + ": " + err.Error())
			continue
		}
		s := &http.Server{Handler: l.Handler, ReadHeaderTimeout: 10 * time.Second,
			IdleTimeout: 60 * time.Second, MaxHeaderBytes: 16 << 10}
		l.servers[addr] = s
		Log.Info("listening on " + addr)
		go func(addr string) {

			err := s.Serve(ln)
			l.mu.Lock()
			if l.servers[addr] == s {
				delete(l.servers, addr)
				Log.Warn("stopped listening on " + addr + ": " + err.Error())
			}
			l.mu.Unlock()
		}(addr)
	}
}

func (l *Listeners) Reset() {
	l.mu.Lock()
	defer l.mu.Unlock()
	for addr, s := range l.servers {
		delete(l.servers, addr)
		s.Close()
	}
	l.notified = ""
}
