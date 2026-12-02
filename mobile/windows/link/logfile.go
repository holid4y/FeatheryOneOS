package link

import (
	"fmt"
	"io"
	"os"
	"sync"
	"time"
)

type Logger struct {
	mu   sync.Mutex
	path string
	out  io.Writer
}

var Log = &Logger{out: os.Stderr}

const logLimit = 1 << 20

func (l *Logger) ToFile(path string) {
	l.mu.Lock()
	l.path = path
	l.mu.Unlock()
}

func (l *Logger) write(level, msg string) {
	line := fmt.Sprintf("%s %s %s\n", time.Now().Format("2006-01-02 15:04:05"), level, msg)
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.path == "" {
		io.WriteString(l.out, line)
		return
	}
	if info, err := os.Stat(l.path); err == nil && info.Size() > logLimit {
		os.Rename(l.path, l.path+".1")
	}
	f, err := os.OpenFile(l.path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644)
	if err != nil {
		io.WriteString(os.Stderr, line)
		return
	}
	f.WriteString(line)
	f.Close()
}

func (l *Logger) Info(msg string)  { l.write("info", msg) }
func (l *Logger) Warn(msg string)  { l.write("warn", msg) }
func (l *Logger) Error(msg string) { l.write("error", msg) }
