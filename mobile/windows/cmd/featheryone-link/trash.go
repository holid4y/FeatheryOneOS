//go:build windows

package main

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"time"
	"unsafe"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
)

var (
	shell32              = windows.NewLazySystemDLL("shell32.dll")
	procSHFileOperationW = shell32.NewProc("SHFileOperationW")
)

type shFileOp struct {
	hwnd         uintptr
	wFunc        uint32
	from         *uint16
	to           *uint16
	flags        uint16
	aborted      int32
	nameMappings uintptr
	title        *uint16
}

const (
	foDelete            = 3
	fofSilent           = 0x0004
	fofNoConfirmation   = 0x0010
	fofAllowUndo        = 0x0040
	fofNoErrorUI        = 0x0400
	fofWantNukeWarning  = 0x4000
	trashHelperDeadline = 60 * time.Second
)

func trashHelper() error {
	runtime.LockOSThread()
	windows.CoInitializeEx(0, windows.COINIT_APARTMENTTHREADED)
	in := bufio.NewScanner(os.Stdin)
	in.Buffer(make([]byte, 64<<10), 1<<20)
	out := bufio.NewWriter(os.Stdout)
	defer out.Flush()
	for in.Scan() {
		path := strings.TrimSpace(in.Text())
		if path == "" {
			continue
		}
		if _, err := os.Lstat(path); err != nil {
			fmt.Fprintln(out, "error not found")
			out.Flush()
			continue
		}

		from, err := windows.UTF16FromString(path)
		if err != nil {
			fmt.Fprintln(out, "error invalid path")
			continue
		}
		from = append(from, 0)
		op := shFileOp{wFunc: foDelete, from: &from[0],
			flags: fofAllowUndo | fofNoConfirmation | fofSilent | fofNoErrorUI | fofWantNukeWarning}
		r, _, _ := procSHFileOperationW.Call(uintptr(unsafe.Pointer(&op)))
		switch {
		case r != 0:
			fmt.Fprintf(out, "error Windows code %d\n", r)
		case op.aborted != 0:
			fmt.Fprintln(out, "error cancelled")
		default:
			fmt.Fprintln(out, "ok")
		}
		out.Flush()
	}
	return in.Err()
}

func (m *machine) trash(paths []string) []error {
	errs := make([]error, len(paths))
	fill := func(err error) []error {
		for i := range errs {
			if errs[i] == nil {
				errs[i] = err
			}
		}
		return errs
	}
	if m.asService && m.Session() == link.SessionLogin {
		return fill(link.Fail(409, "conflict", "Sign in to Windows to use the recycle bin: it is per user."))
	}
	self := installed
	if !m.asService {
		self, _ = os.Executable()
	}
	input := strings.Join(paths, "\n") + "\n"
	out, err := m.runAsUserIO(`"`+self+`" trash`, input, trashHelperDeadline)
	lines := strings.Split(strings.TrimSpace(strings.ReplaceAll(out, "\r", "")), "\n")
	for i := range paths {
		switch {
		case i < len(lines) && lines[i] == "ok":
		case i < len(lines) && strings.HasPrefix(lines[i], "error "):
			errs[i] = errors.New(strings.TrimPrefix(lines[i], "error "))
		}
	}
	if err != nil {
		link.Log.Warn("recycle bin: " + err.Error())
		return fill(errors.New("Windows did not answer in time (too big for the recycle bin?); nothing was deleted"))
	}
	return fill(errors.New("no answer from Windows"))
}

func (m *machine) runAsUserIO(cmdline, input string, deadline time.Duration) (string, error) {
	if !m.asService {
		parts := splitCommand(cmdline)
		cmd := exec.Command(parts[0], parts[1:]...)
		cmd.SysProcAttr = &windows.SysProcAttr{HideWindow: true}
		cmd.Stdin = strings.NewReader(input)
		var out bytes.Buffer
		cmd.Stdout = &out
		if err := cmd.Start(); err != nil {
			return "", err
		}
		done := make(chan error, 1)
		go func() { done <- cmd.Wait() }()
		select {
		case err := <-done:
			return out.String(), err
		case <-time.After(deadline):
			cmd.Process.Kill()
			<-done
			return out.String(), errors.New("timed out")
		}
	}
	var token windows.Token
	if err := windows.WTSQueryUserToken(windows.WTSGetActiveConsoleSessionId(), &token); err != nil {
		return "", link.Fail(409, "conflict", "Nobody is signed in to Windows yet.")
	}
	defer token.Close()
	var env *uint16
	if err := windows.CreateEnvironmentBlock(&env, token, false); err != nil {
		return "", err
	}
	defer windows.DestroyEnvironmentBlock(env)
	sa := windows.SecurityAttributes{InheritHandle: 1}
	sa.Length = uint32(unsafe.Sizeof(sa))
	var inR, inW, outR, outW windows.Handle
	if err := windows.CreatePipe(&inR, &inW, &sa, 0); err != nil {
		return "", err
	}
	if err := windows.CreatePipe(&outR, &outW, &sa, 0); err != nil {
		windows.CloseHandle(inR)
		windows.CloseHandle(inW)
		return "", err
	}

	windows.SetHandleInformation(inW, windows.HANDLE_FLAG_INHERIT, 0)
	windows.SetHandleInformation(outR, windows.HANDLE_FLAG_INHERIT, 0)
	si := windows.StartupInfo{Desktop: windows.StringToUTF16Ptr(`winsta0\default`),
		Flags: windows.STARTF_USESHOWWINDOW | windows.STARTF_USESTDHANDLES, ShowWindow: windows.SW_HIDE,
		StdInput: inR, StdOutput: outW, StdErr: outW}
	si.Cb = uint32(unsafe.Sizeof(si))
	var pi windows.ProcessInformation
	err := windows.CreateProcessAsUser(token, nil, windows.StringToUTF16Ptr(cmdline), nil, nil, true,
		windows.CREATE_UNICODE_ENVIRONMENT|windows.CREATE_NO_WINDOW, env, nil, &si, &pi)
	windows.CloseHandle(inR)
	windows.CloseHandle(outW)
	if err != nil {
		windows.CloseHandle(inW)
		windows.CloseHandle(outR)
		return "", fmt.Errorf("open in the user session: %w", err)
	}
	defer windows.CloseHandle(pi.Thread)
	defer windows.CloseHandle(pi.Process)
	stdin := os.NewFile(uintptr(inW), "stdin")
	stdout := os.NewFile(uintptr(outR), "stdout")
	go func() {
		io.WriteString(stdin, input)
		stdin.Close()
	}()
	read := make(chan string, 1)
	go func() {
		data, _ := io.ReadAll(stdout)
		stdout.Close()
		read <- string(data)
	}()
	ev, _ := windows.WaitForSingleObject(pi.Process, uint32(deadline.Milliseconds()))
	if ev != windows.WAIT_OBJECT_0 {
		windows.TerminateProcess(pi.Process, 1)
		windows.WaitForSingleObject(pi.Process, 5000)
		return <-read, errors.New("timed out")
	}
	return <-read, nil
}

func splitCommand(cmdline string) []string {
	var parts []string
	var cur strings.Builder
	quoted := false
	for _, r := range cmdline {
		switch {
		case r == '"':
			quoted = !quoted
		case r == ' ' && !quoted:
			if cur.Len() > 0 {
				parts = append(parts, cur.String())
				cur.Reset()
			}
		default:
			cur.WriteRune(r)
		}
	}
	if cur.Len() > 0 {
		parts = append(parts, cur.String())
	}
	return parts
}
