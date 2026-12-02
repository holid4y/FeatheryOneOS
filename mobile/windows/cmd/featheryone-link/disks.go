//go:build windows

package main

import (
	"strings"
	"unsafe"

	"featheryone-link-windows/link"
	"golang.org/x/sys/windows"
)

const ioctlDiskGetPartitionInfoEx = 0x00070048

var hiddenPartitions = map[windows.GUID]bool{
	{Data1: 0xC12A7328, Data2: 0xF81F, Data3: 0x11D2, Data4: [8]byte{0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B}}: true,
	{Data1: 0xE3C9E316, Data2: 0x0B5C, Data3: 0x4DB8, Data4: [8]byte{0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE}}: true,
	{Data1: 0xDE94BBA4, Data2: 0x06D1, Data3: 0x4D40, Data4: [8]byte{0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC}}: true,
}

func systemPartition(letter, fs string, total uint64) bool {
	path, _ := windows.UTF16PtrFromString(`\\.\` + letter)
	h, err := windows.CreateFile(path, 0, windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE, nil, windows.OPEN_EXISTING, 0, 0)
	if err == nil {
		defer windows.CloseHandle(h)

		var info [144]byte
		var got uint32
		if windows.DeviceIoControl(h, ioctlDiskGetPartitionInfoEx, nil, 0, &info[0], uint32(len(info)), &got, nil) == nil {
			switch *(*uint32)(unsafe.Pointer(&info[0])) {
			case 1:
				return hiddenPartitions[*(*windows.GUID)(unsafe.Pointer(&info[32]))]
			case 0:
				kind := info[32]
				return kind == 0xEF || kind == 0x27
			}
		}
	}
	return strings.HasPrefix(strings.ToUpper(fs), "FAT") && total < 2<<30
}

type volume struct {
	letter, label, fs string
	system            bool
	free, total       uint64
}

func volumes() []volume {
	mask, err := windows.GetLogicalDrives()
	if err != nil {
		return nil
	}
	systemDrive := strings.ToUpper(envOr("SystemDrive", "C:"))
	var found []volume
	for i := 0; i < 26; i++ {
		if mask&(1<<i) == 0 {
			continue
		}
		letter := string(rune('A'+i)) + ":"
		root, _ := windows.UTF16PtrFromString(letter + `\`)
		if windows.GetDriveType(root) != windows.DRIVE_FIXED {
			continue
		}
		var free, total, totalFree uint64
		if windows.GetDiskFreeSpaceEx(root, &free, &total, &totalFree) != nil {
			continue
		}
		name := make([]uint16, windows.MAX_PATH+1)
		fsName := make([]uint16, windows.MAX_PATH+1)
		v := volume{letter: letter, label: letter, system: letter == systemDrive, free: free, total: total}
		if windows.GetVolumeInformation(root, &name[0], uint32(len(name)), nil, nil, nil, &fsName[0], uint32(len(fsName))) == nil {
			v.fs = windows.UTF16ToString(fsName)
			if n := windows.UTF16ToString(name); n != "" {
				v.label = n + " (" + letter + ")"
			}
		}
		if !v.system && systemPartition(letter, v.fs, total) {
			continue
		}
		if v.system && v.label == letter {
			v.label = "Windows (" + letter + ")"
		}
		found = append(found, v)
	}
	return found
}

func disks() []link.Disk {
	var found []link.Disk
	for _, v := range volumes() {
		f, t := v.free, v.total
		found = append(found, link.Disk{ID: v.letter, Label: v.label, Mounted: true, Free: &f, Total: &t})
	}
	return found
}
