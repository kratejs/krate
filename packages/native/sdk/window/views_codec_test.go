package window

import (
	"reflect"
	"testing"

	"github.com/kratejs/krate/packages/native/sdk/internal/codec"
	"github.com/kratejs/krate/packages/native/wire"
)

// TestLayoutCodecFixedPane: a pane's fixed width and height survive the wire.
func TestLayoutCodecFixedPane(t *testing.T) {
	in := Split("vertical", 0, &Layout{View: "title", Height: 40},
		Split("horizontal", 0.3, &Layout{View: "side", Width: 240, MinHeight: 10}, Pane("main")))
	e := wire.NewEncoder()
	e.BeginArray()
	encodeLayout(e, in)
	e.EndArray()
	frame, err := e.Finish()
	if err != nil {
		t.Fatal(err)
	}
	d, err := wire.NewDecoder(frame)
	if err != nil {
		t.Fatal(err)
	}
	r := codec.Args(d, "test")
	out := decodeLayout(r)
	if err := r.Err(); err != nil {
		t.Fatal(err)
	}
	if !reflect.DeepEqual(in, out) {
		t.Errorf("round trip:\n got %+v\nwant %+v", out, in)
	}
}
