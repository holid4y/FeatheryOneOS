//go:build windows

package main

import (
	"errors"
	"runtime"
	"syscall"
	"unsafe"

	"featheryone-link-windows/link"
	"github.com/go-ole/go-ole"
	"github.com/moutend/go-wca/pkg/wca"
)

type audioDevices struct{}

type endpoint struct {
	id     string
	name   string
	volume *wca.IAudioEndpointVolume
}

var errNoAudio = link.Fail(503, "unavailable", "Windows audio did not respond.")

func withCOM(fn func(*wca.IMMDeviceEnumerator) error) error {
	runtime.LockOSThread()
	defer runtime.UnlockOSThread()
	if err := ole.CoInitializeEx(0, ole.COINIT_MULTITHREADED); err != nil {
		var oleErr *ole.OleError
		if !errors.As(err, &oleErr) || oleErr.Code() != 1 {
			return errNoAudio
		}
	}
	defer ole.CoUninitialize()
	var enum *wca.IMMDeviceEnumerator
	if err := wca.CoCreateInstance(wca.CLSID_MMDeviceEnumerator, 0, wca.CLSCTX_ALL, wca.IID_IMMDeviceEnumerator, &enum); err != nil {
		return errNoAudio
	}
	defer enum.Release()
	return fn(enum)
}

func endpoints(enum *wca.IMMDeviceEnumerator, flow uint32) []endpoint {
	var coll *wca.IMMDeviceCollection
	if enum.EnumAudioEndpoints(flow, wca.DEVICE_STATE_ACTIVE, &coll) != nil {
		return nil
	}
	defer coll.Release()
	var count uint32
	coll.GetCount(&count)
	var found []endpoint
	for i := uint32(0); i < count; i++ {
		var dev *wca.IMMDevice
		if coll.Item(i, &dev) != nil {
			continue
		}
		e := endpoint{}
		dev.GetId(&e.id)
		e.name = friendlyName(dev)
		if dev.Activate(wca.IID_IAudioEndpointVolume, wca.CLSCTX_ALL, nil, &e.volume) != nil {
			e.volume = nil
		}
		dev.Release()
		if e.id != "" && e.volume != nil {
			found = append(found, e)
		}
	}
	return found
}

func release(list []endpoint) {
	for _, e := range list {
		e.volume.Release()
	}
}

func friendlyName(dev *wca.IMMDevice) string {
	var store *wca.IPropertyStore
	if dev.OpenPropertyStore(wca.STGM_READ, &store) != nil {
		return ""
	}
	defer store.Release()
	var pv wca.PROPVARIANT
	if store.GetValue(&wca.PKEY_Device_FriendlyName, &pv) != nil {
		return ""
	}
	return pv.String()
}

func defaultID(enum *wca.IMMDeviceEnumerator, flow uint32) string {
	var dev *wca.IMMDevice
	if enum.GetDefaultAudioEndpoint(flow, wca.EConsole, &dev) != nil {
		return ""
	}
	defer dev.Release()
	var id string
	dev.GetId(&id)
	return id
}

func level(v *wca.IAudioEndpointVolume) (int, bool) {
	var scalar float32
	var muted bool
	v.GetMasterVolumeLevelScalar(&scalar)
	v.GetMute(&muted)
	return int(scalar*100 + 0.5), muted
}

func (a *audioDevices) state() (link.AudioState, error) {
	st := link.AudioState{Outputs: []link.AudioOutput{}}
	err := withCOM(func(enum *wca.IMMDeviceEnumerator) error {
		def := defaultID(enum, wca.ERender)
		outputs := endpoints(enum, wca.ERender)
		defer release(outputs)
		for _, e := range outputs {
			vol, muted := level(e.volume)
			isDefault := e.id == def
			st.Outputs = append(st.Outputs, link.AudioOutput{Name: e.id, Description: e.name, Default: isDefault, Volume: &vol, Muted: muted})
			if isDefault {
				v, m := vol, muted
				st.Volume, st.Muted = &v, &m
			}
		}
		mics := endpoints(enum, wca.ECapture)
		defer release(mics)
		if len(mics) > 0 {
			all := true
			for _, e := range mics {
				if _, muted := level(e.volume); !muted {
					all = false
				}
			}
			st.MicMuted = &all
		}
		return nil
	})
	return st, err
}

func withDefaultOutput(fn func(*wca.IAudioEndpointVolume) error) error {
	return withCOM(func(enum *wca.IMMDeviceEnumerator) error {
		var dev *wca.IMMDevice
		if enum.GetDefaultAudioEndpoint(wca.ERender, wca.EConsole, &dev) != nil {
			return link.Fail(409, "conflict", "No active audio output on the PC.")
		}
		defer dev.Release()
		var vol *wca.IAudioEndpointVolume
		if dev.Activate(wca.IID_IAudioEndpointVolume, wca.CLSCTX_ALL, nil, &vol) != nil {
			return errNoAudio
		}
		defer vol.Release()
		return fn(vol)
	})
}

func (a *audioDevices) setVolume(percent int) error {
	return withDefaultOutput(func(v *wca.IAudioEndpointVolume) error {
		if v.SetMasterVolumeLevelScalar(float32(percent)/100, nil) != nil {
			return errNoAudio
		}
		return nil
	})
}

func (a *audioDevices) setMute(muted bool) error {
	return withDefaultOutput(func(v *wca.IAudioEndpointVolume) error {
		if v.SetMute(muted, nil) != nil {
			return errNoAudio
		}
		return nil
	})
}

func (a *audioDevices) setMic(muted bool) error {
	return withCOM(func(enum *wca.IMMDeviceEnumerator) error {
		mics := endpoints(enum, wca.ECapture)
		defer release(mics)
		if len(mics) == 0 {
			return link.Fail(409, "conflict", "No microphone found on the PC.")
		}
		for _, e := range mics {
			if e.volume.SetMute(muted, nil) != nil {
				return errNoAudio
			}
		}
		return nil
	})
}

var (
	clsidPolicyConfig = &ole.GUID{Data1: 0x870AF99C, Data2: 0x171D, Data3: 0x4F9E,
		Data4: [8]byte{0xAF, 0x0D, 0xE6, 0x3D, 0xF4, 0x0C, 0x2B, 0xC9}}
	iidPolicyConfig = &ole.GUID{Data1: 0xF8679F50, Data2: 0x850A, Data3: 0x41CF,
		Data4: [8]byte{0x9C, 0x72, 0x43, 0x0F, 0x29, 0x02, 0x90, 0xC8}}
)

func (a *audioDevices) setOutput(id string) error {
	return withCOM(func(enum *wca.IMMDeviceEnumerator) error {
		outputs := endpoints(enum, wca.ERender)
		known := false
		for _, e := range outputs {
			known = known || e.id == id
		}
		release(outputs)
		if !known {
			return link.Fail(404, "not_found", "That audio output no longer exists on the PC.")
		}
		var policy *ole.IUnknown
		if err := wca.CoCreateInstance(clsidPolicyConfig, 0, wca.CLSCTX_ALL, iidPolicyConfig, &policy); err != nil {
			return errNoAudio
		}
		defer policy.Release()
		vtable := (*[15]uintptr)(unsafe.Pointer(policy.RawVTable))
		name, err := syscall.UTF16PtrFromString(id)
		if err != nil {
			return link.Fail(400, "bad_request", "Invalid output name.")
		}
		for role := uintptr(0); role < 3; role++ {
			hr, _, _ := syscall.SyscallN(vtable[13], uintptr(unsafe.Pointer(policy)), uintptr(unsafe.Pointer(name)), role)
			if hr != 0 {
				return link.Fail(503, "unavailable", "Windows did not accept the audio output change.")
			}
		}
		return nil
	})
}
