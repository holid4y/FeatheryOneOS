package link

import (
	"encoding/binary"
	"unicode/utf16"
)

func ShellLinkTarget(data []byte) string {
	const (
		headerSize     = 0x4C
		hasIDList      = 0x1
		hasLinkInfo    = 0x2
		localBasePath  = 0x1
		unicodeOffsets = 0x24
	)
	if len(data) < headerSize || binary.LittleEndian.Uint32(data) != headerSize {
		return ""
	}
	flags := binary.LittleEndian.Uint32(data[0x14:])
	pos := headerSize
	if flags&hasIDList != 0 {
		if pos+2 > len(data) {
			return ""
		}
		pos += 2 + int(binary.LittleEndian.Uint16(data[pos:]))
	}
	if flags&hasLinkInfo == 0 || pos+28 > len(data) {
		return ""
	}
	info := data[pos:]
	size := int(binary.LittleEndian.Uint32(info))
	headerLen := int(binary.LittleEndian.Uint32(info[4:]))
	if size < 28 || size > len(info) {
		return ""
	}
	info = info[:size]
	if binary.LittleEndian.Uint32(info[8:])&localBasePath == 0 {
		return ""
	}
	if headerLen >= unicodeOffsets && size >= 36 {
		base := wideAt(info, int(binary.LittleEndian.Uint32(info[28:])))
		suffix := wideAt(info, int(binary.LittleEndian.Uint32(info[32:])))
		if base != "" {
			return joinLink(base, suffix)
		}
	}
	base := ansiAt(info, int(binary.LittleEndian.Uint32(info[16:])))
	suffix := ansiAt(info, int(binary.LittleEndian.Uint32(info[24:])))
	return joinLink(base, suffix)
}

func joinLink(base, suffix string) string {
	if base == "" || suffix == "" {
		return base
	}
	if base[len(base)-1] == '\\' {
		return base + suffix
	}
	return base + `\` + suffix
}

func ansiAt(b []byte, off int) string {
	if off <= 0 || off >= len(b) {
		return ""
	}
	end := off
	for end < len(b) && b[end] != 0 {
		end++
	}

	return string(b[off:end])
}

func wideAt(b []byte, off int) string {
	if off <= 0 || off+1 >= len(b) {
		return ""
	}
	var units []uint16
	for i := off; i+1 < len(b); i += 2 {
		u := binary.LittleEndian.Uint16(b[i:])
		if u == 0 {
			break
		}
		units = append(units, u)
	}
	return string(utf16.Decode(units))
}
