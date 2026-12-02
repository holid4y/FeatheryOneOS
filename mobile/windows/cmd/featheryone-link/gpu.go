//go:build windows

package main

import (
	"strings"
	"sync"
	"time"
	"unsafe"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
	"golang.org/x/sys/windows/registry"
)

var (
	pdh                      = windows.NewLazySystemDLL("pdh.dll")
	procPdhOpenQuery         = pdh.NewProc("PdhOpenQueryW")
	procPdhAddEnglishCounter = pdh.NewProc("PdhAddEnglishCounterW")
	procPdhCollectQueryData  = pdh.NewProc("PdhCollectQueryData")
	procPdhGetFormattedArray = pdh.NewProc("PdhGetFormattedCounterArrayW")
)

const (
	pdhFmtDouble  = 0x00000200
	pdhMoreData   = 0x800007D2
	deviceClasses = `SYSTEM\CurrentControlSet\Control\Class`
)

type adapter struct {
	name    string
	vramMiB int
}

type gpuReader struct {
	mu        sync.Mutex
	adapters  []adapter
	readAt    time.Time
	query     uintptr
	engine    uintptr
	dedicated uintptr
	broken    bool
	adl       adlReader
}

func newGPUReader() *gpuReader { return &gpuReader{} }

func displayClass() (registry.Key, bool) {
	classes, err := registry.OpenKey(registry.LOCAL_MACHINE, deviceClasses, registry.ENUMERATE_SUB_KEYS)
	if err != nil {
		return 0, false
	}
	defer classes.Close()
	names, _ := classes.ReadSubKeyNames(-1)
	for _, name := range names {
		k, err := registry.OpenKey(classes, name, registry.QUERY_VALUE|registry.ENUMERATE_SUB_KEYS)
		if err != nil {
			continue
		}
		if class, _, _ := k.GetStringValue("Class"); class == "Display" {
			return k, true
		}
		k.Close()
	}
	return 0, false
}

func readAdapters() []adapter {
	root, ok := displayClass()
	if !ok {
		return nil
	}
	defer root.Close()
	names, _ := root.ReadSubKeyNames(-1)
	var found []adapter
	for _, sub := range names {
		k, err := registry.OpenKey(root, sub, registry.QUERY_VALUE)
		if err != nil {
			continue
		}
		desc, _, _ := k.GetStringValue("DriverDesc")
		size, _, err := k.GetIntegerValue("HardwareInformation.qwMemorySize")
		if err != nil {
			if raw, _, e := k.GetBinaryValue("HardwareInformation.MemorySize"); e == nil && len(raw) >= 4 {
				size = uint64(raw[0]) | uint64(raw[1])<<8 | uint64(raw[2])<<16 | uint64(raw[3])<<24
			}
		}
		k.Close()
		if desc == "" || size == 0 || strings.Contains(desc, "Basic Display") {
			continue
		}
		found = append(found, adapter{name: desc, vramMiB: int(size >> 20)})
	}
	return found
}

func (g *gpuReader) open() bool {
	if g.query != 0 || g.broken {
		return g.query != 0
	}
	if r, _, _ := procPdhOpenQuery.Call(0, 0, uintptr(unsafe.Pointer(&g.query))); r != 0 {
		g.broken = true
		return false
	}
	add := func(path string, counter *uintptr) {
		p, _ := windows.UTF16PtrFromString(path)
		if r, _, _ := procPdhAddEnglishCounter.Call(g.query, uintptr(unsafe.Pointer(p)), 0, uintptr(unsafe.Pointer(counter))); r != 0 {
			*counter = 0
		}
	}
	add(`\GPU Engine(*engtype_3D)\Utilization Percentage`, &g.engine)
	add(`\GPU Adapter Memory(*)\Dedicated Usage`, &g.dedicated)
	if g.engine == 0 && g.dedicated == 0 {
		link.Log.Warn("GPU counters unavailable on this Windows; the app shows only name and total VRAM")
		g.broken = true
		return false
	}

	procPdhCollectQueryData.Call(g.query)
	time.Sleep(150 * time.Millisecond)
	return true
}

func values(counter uintptr) ([]float64, bool) {
	if counter == 0 {
		return nil, false
	}
	var size, count uint32
	r, _, _ := procPdhGetFormattedArray.Call(counter, pdhFmtDouble, uintptr(unsafe.Pointer(&size)), uintptr(unsafe.Pointer(&count)), 0)
	if r != pdhMoreData || size == 0 {
		return nil, false
	}
	buf := make([]byte, size)
	r, _, _ = procPdhGetFormattedArray.Call(counter, pdhFmtDouble, uintptr(unsafe.Pointer(&size)), uintptr(unsafe.Pointer(&count)), uintptr(unsafe.Pointer(&buf[0])))
	if r != 0 {
		return nil, false
	}

	const item = 24
	out := make([]float64, 0, count)
	for i := uint32(0); i < count && int(i+1)*item <= len(buf); i++ {
		base := int(i) * item
		if status := *(*uint32)(unsafe.Pointer(&buf[base+8])); status != 0 && status != 1 {
			continue
		}
		out = append(out, *(*float64)(unsafe.Pointer(&buf[base+16])))
	}
	return out, true
}

func (g *gpuReader) read() []link.GPU {
	g.mu.Lock()
	defer g.mu.Unlock()
	if g.adapters == nil || time.Since(g.readAt) > 10*time.Minute {
		g.adapters, g.readAt = readAdapters(), time.Now()
	}
	if len(g.adapters) == 0 {
		return nil
	}
	gpus := make([]link.GPU, len(g.adapters))
	for i, a := range g.adapters {
		gpus[i] = link.GPU{Name: a.name, VRAMTotalMB: a.vramMiB}
	}

	if g.open() {
		procPdhCollectQueryData.Call(g.query)
		if engines, ok := values(g.engine); ok && len(engines) > 0 {
			total := 0.0
			for _, v := range engines {
				total += v
			}
			busy := int(min(100, total) + 0.5)
			gpus[0].Busy = &busy
		}
		if mem, ok := values(g.dedicated); ok {
			top := 0.0
			for _, v := range mem {
				top = max(top, v)
			}
			gpus[0].VRAMUsedMB = int(top) >> 20
		}
	}

	for _, s := range g.adl.read() {
		i := 0
		for j, gpu := range gpus {
			if strings.EqualFold(gpu.Name, s.name) {
				i = j
				break
			}
		}
		gpus[i].Temp, gpus[i].Junction, gpus[i].PowerW = s.temp, s.junction, s.powerW
		if s.busy != nil {
			gpus[i].Busy = s.busy
		}
	}
	return gpus
}
