package link

import (
	"crypto/rand"
	"encoding/base64"
	"math"
	"sync"
	"time"
)

type Confirmations struct {
	mu      sync.Mutex
	pending map[string]confirmation
	now     func() time.Time
}

type confirmation struct {
	device, action string
	expires        time.Time
}

const confirmTTL = 30 * time.Second

func NewConfirmations(now func() time.Time) *Confirmations {
	return &Confirmations{pending: map[string]confirmation{}, now: now}
}

func (c *Confirmations) Prepare(device, action string) string {
	buf := make([]byte, 16)
	if _, err := rand.Read(buf); err != nil {
		panic(err)
	}
	nonce := base64.RawURLEncoding.EncodeToString(buf)
	now := c.now()
	c.mu.Lock()
	defer c.mu.Unlock()
	for n, p := range c.pending {
		if !p.expires.After(now) {
			delete(c.pending, n)
		}
	}
	c.pending[nonce] = confirmation{device, action, now.Add(confirmTTL)}
	return nonce
}

func (c *Confirmations) Consume(device, action, nonce string) error {
	if nonce == "" {
		return Fail(400, "bad_request", "Missing confirmation (nonce).")
	}
	c.mu.Lock()
	entry, ok := c.pending[nonce]
	delete(c.pending, nonce)
	c.mu.Unlock()
	if !ok || !entry.expires.After(c.now()) {
		return Fail(410, "expired", "The confirmation expired. Confirm again.")
	}
	if entry.device != device || entry.action != action {
		return Fail(403, "forbidden", "This confirmation is not valid for that.")
	}
	return nil
}

type Limiter struct {
	mu      sync.Mutex
	buckets map[string]*bucket
	now     func() time.Time
}

type bucket struct {
	tokens float64
	last   time.Time
}

func NewLimiter(now func() time.Time) *Limiter {
	return &Limiter{buckets: map[string]*bucket{}, now: now}
}

func (l *Limiter) Wait(key string, rate float64, burst int) int {
	now := l.now()
	l.mu.Lock()
	defer l.mu.Unlock()
	b, ok := l.buckets[key]
	if !ok {
		if len(l.buckets) > 4096 {
			l.buckets = map[string]*bucket{}
		}
		b = &bucket{tokens: float64(burst), last: now}
		l.buckets[key] = b
	}
	b.tokens = math.Min(float64(burst), b.tokens+now.Sub(b.last).Seconds()*rate)
	b.last = now
	if b.tokens >= 1 {
		b.tokens--
		return 0
	}
	return int(math.Max(1, math.Ceil((1-b.tokens)/rate)))
}
