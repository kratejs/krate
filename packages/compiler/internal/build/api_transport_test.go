package build

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
	"time"
)

func TestAPITransportBurst(t *testing.T) {
	transport := newAPITransport(2 * time.Second)
	defer transport.CloseIdleConnections()
	if cap(transport.starts) == 0 || cap(transport.starts) > 96 {
		t.Fatal("unexpected API listener admission limit")
	}
	transport.starts = make(chan struct{}, 1)
	release := make(chan struct{})
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/stream" {
			w.(http.Flusher).Flush()
			<-release
		}
	}))
	defer server.Close()
	defer close(release)
	client := &http.Client{Transport: transport, Timeout: 2 * time.Second}
	stream, err := client.Get(server.URL + "/stream")
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Body.Close()
	// A live stream must release its slot once the headers arrive.
	response, err := client.Get(server.URL)
	if err != nil {
		t.Fatal(err)
	}
	response.Body.Close()
	// Requests cancelled while waiting for admission must not reach the sidecar.
	transport.starts <- struct{}{}
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Millisecond)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, server.URL, nil)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = transport.RoundTrip(req); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("queued request: %v", err)
	}
	<-transport.starts
}

func TestAPITransportNestedRequest(t *testing.T) {
	transport := newAPITransport(2 * time.Second)
	defer transport.CloseIdleConnections()
	transport.starts = make(chan struct{}, 1)
	client := &http.Client{Transport: transport, Timeout: 2 * time.Second}
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == "/outer" {
			inner, err := client.Get("http://" + r.Host + "/inner")
			if err != nil {
				t.Errorf("nested request: %v", err)
				w.WriteHeader(http.StatusBadGateway)
				return
			}
			inner.Body.Close()
			w.WriteHeader(inner.StatusCode)
			return
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	defer server.Close()
	outer, err := client.Get(server.URL + "/outer")
	if err != nil {
		t.Fatal(err)
	}
	defer outer.Body.Close()
	if outer.StatusCode != http.StatusNoContent {
		t.Fatalf("inner returned %d", outer.StatusCode)
	}
}
