//go:build windows

package main

import (
	"strings"
	"sync"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

var (
	atiadl         = windows.NewLazySystemDLL("atiadlxx.dll")
	adlCreate      = atiadl.NewProc("ADL2_Main_Control_Create")
	adlAdapterNum  = atiadl.NewProc("ADL2_Adapter_NumberOfAdapters_Get")
	adlAdapterInfo = atiadl.NewProc("ADL2_Adapter_AdapterInfo_Get")
	adlPMLog       = atiadl.NewProc("ADL2_New_QueryPMLogData_Get")

	kernelLocalAlloc = kernel32.NewProc("LocalAlloc")

	adlAlloc = windows.NewCallback(func(size uintptr) uintptr {
		p, _, _ := kernelLocalAlloc.Call(0x40, size&0xFFFFFFFF)
		return p
	})
)

const (
	pmlogTempEdge    = 8
	pmlogActivityGfx = 19
	pmlogAsicPower   = 23
	pmlogTempHotspot = 27
	pmlogMaxSensors  = 256
	adlInfoSize      = 1572
	adlVendorAMD     = 1002
)

type adlSensors struct {
	name     string
	temp     *float64
	junction *float64
	powerW   *float64
	busy     *int
	raw      map[int]int
}

type adlReader struct {
	mu       sync.Mutex
	ctx      uintptr
	adapters []adlAdapter
	failedAt time.Time
}

type adlAdapter struct {
	index int32
	name  string
}

func (a *adlReader) open() bool {
	if a.ctx != 0 {
		return true
	}

	if !a.failedAt.IsZero() && time.Since(a.failedAt) < 10*time.Minute {
		return false
	}
	fail := func() bool { a.failedAt = time.Now(); return false }
	if atiadl.Load() != nil || adlCreate.Find() != nil || adlPMLog.Find() != nil {
		return fail()
	}
	var ctx uintptr
	if r, _, _ := adlCreate.Call(adlAlloc, 1, uintptr(unsafe.Pointer(&ctx))); int32(r) != 0 || ctx == 0 {
		return fail()
	}
	var count int32
	if r, _, _ := adlAdapterNum.Call(ctx, uintptr(unsafe.Pointer(&count))); int32(r) != 0 || count <= 0 || count > 64 {
		return fail()
	}
	buf := make([]byte, adlInfoSize*int(count))
	if r, _, _ := adlAdapterInfo.Call(ctx, uintptr(unsafe.Pointer(&buf[0])), uintptr(len(buf))); int32(r) != 0 {
		return fail()
	}

	seen := map[int32]bool{}
	var found []adlAdapter
	for i := 0; i < int(count); i++ {
		base := i * adlInfoSize
		at := func(off int) int32 { return *(*int32)(unsafe.Pointer(&buf[base+off])) }
		vendor, bus := at(276), at(264)
		if (vendor != adlVendorAMD && vendor != 0x1002) || seen[bus] {
			continue
		}
		seen[bus] = true
		name := buf[base+280 : base+536]
		if n := strings.IndexByte(string(name), 0); n >= 0 {
			name = name[:n]
		}
		found = append(found, adlAdapter{index: at(4), name: strings.TrimSpace(string(name))})
	}
	if len(found) == 0 {
		return fail()
	}
	a.ctx, a.adapters = ctx, found
	return true
}

func (a *adlReader) read() []adlSensors {
	a.mu.Lock()
	defer a.mu.Unlock()
	if !a.open() {
		return nil
	}
	var out []adlSensors
	for _, ad := range a.adapters {

		var data struct {
			size    int32
			sensors [pmlogMaxSensors][2]int32
		}
		data.size = int32(unsafe.Sizeof(data))
		if r, _, _ := adlPMLog.Call(a.ctx, uintptr(ad.index), uintptr(unsafe.Pointer(&data))); int32(r) != 0 {
			continue
		}
		s := adlSensors{name: ad.name, raw: map[int]int{}}
		for i, v := range data.sensors {
			if v[0] != 0 {
				s.raw[i] = int(v[1])
			}
		}
		celsius := func(i int) *float64 {
			if v, ok := s.raw[i]; ok && v > 0 && v < 150 {
				f := float64(v)
				return &f
			}
			return nil
		}
		s.temp, s.junction = celsius(pmlogTempEdge), celsius(pmlogTempHotspot)
		if v, ok := s.raw[pmlogAsicPower]; ok && v > 0 && v < 1000 {
			w := float64(v)
			s.powerW = &w
		}
		if v, ok := s.raw[pmlogActivityGfx]; ok && v >= 0 && v <= 100 {
			busy := v
			s.busy = &busy
		}
		out = append(out, s)
	}
	return out
}
