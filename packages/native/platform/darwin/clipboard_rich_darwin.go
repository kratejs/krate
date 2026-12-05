//go:build darwin

package darwin

import (
	"errors"

	"github.com/ebitengine/purego/objc"

	"github.com/kratejs/krate/packages/native/platform/caps"
)

var _ caps.RichClipboard = (*App)(nil)

func setPasteboardData(utiType string, b []byte) {
	data := cls("NSData").Send(sel("dataWithBytes:length:"), &b[0], uint(len(b)))
	pasteboard().Send(sel("setData:forType:"), data, nsString(utiType))
}

// WriteRich puts text, HTML, RTF and a PNG image on the first pasteboard
// item, and each file as a further public.file-url item, all in one
// clearContents and writeObjects: call.
func (a *App) WriteRich(d caps.ClipboardData) error {
	if d.Empty() {
		return a.Clear()
	}
	runOnMain(func() {
		withPool(func() {
			objs := cls("NSMutableArray").Send(sel("array"))
			if d.Text != "" || d.HTML != "" || d.RTF != "" || len(d.Image) > 0 {
				item := cls("NSPasteboardItem").Send(sel("alloc")).Send(sel("init"))
				setItemData := func(uti string, b []byte) {
					data := cls("NSData").Send(sel("dataWithBytes:length:"), &b[0], uint(len(b)))
					item.Send(sel("setData:forType:"), data, nsString(uti))
				}
				if d.Text != "" {
					setItemData("public.utf8-plain-text", []byte(d.Text))
				}
				if d.HTML != "" {
					setItemData("public.html", []byte(d.HTML))
				}
				if d.RTF != "" {
					setItemData("public.rtf", []byte(d.RTF))
				}
				if len(d.Image) > 0 {
					setItemData("public.png", d.Image)
				}
				objs.Send(sel("addObject:"), item)
				item.Send(sel("release"))
			}
			for _, p := range d.Files {
				objs.Send(sel("addObject:"), cls("NSURL").Send(sel("fileURLWithPath:"), nsString(p)))
			}
			pb := pasteboard()
			pb.Send(sel("clearContents"))
			pb.Send(sel("writeObjects:"), objs)
		})
	})
	return nil
}

func (a *App) readUTI(uti string) (b []byte) {
	runOnMain(func() {
		withPool(func() { b = dataBytes(pasteboard().Send(sel("dataForType:"), nsString(uti))) })
	})
	return
}

// ReadHTML returns public.html as text.
func (a *App) ReadHTML() (string, error) {
	return caps.DecodeClipboardText(a.readUTI("public.html")), nil
}

// ReadRTF returns public.rtf as text.
func (a *App) ReadRTF() (string, error) {
	return caps.DecodeClipboardText(a.readUTI("public.rtf")), nil
}

// ClipboardFormats lists the pasteboard types, UTIs mapped to MIME names.
func (a *App) ClipboardFormats() (out []string, err error) {
	runOnMain(func() {
		withPool(func() {
			types := pasteboard().Send(sel("types"))
			if types == 0 {
				return
			}
			seen := map[string]bool{}
			n := objcCount(types)
			for i := uint(0); i < n; i++ {
				name := caps.FormatForUTI(goString(types.Send(sel("objectAtIndex:"), i)))
				if name == "NSStringPboardType" {
					name = caps.FormatText
				}
				if !seen[name] {
					seen[name] = true
					out = append(out, name)
				}
			}
		})
	})
	return
}

// ReadFormat returns one pasteboard type's bytes.
func (a *App) ReadFormat(name string) ([]byte, error) {
	return a.readUTI(caps.UTIForFormat(name)), nil
}

// WriteFormat replaces the pasteboard with one type.
func (a *App) WriteFormat(name string, data []byte) error {
	if len(data) == 0 {
		return errors.New("darwin: empty clipboard data for " + name)
	}
	runOnMain(func() {
		withPool(func() {
			pasteboard().Send(sel("clearContents"))
			setPasteboardData(caps.UTIForFormat(name), data)
		})
	})
	return nil
}

func objcCount(arr objc.ID) uint { return objc.Send[uint](arr, sel("count")) }
