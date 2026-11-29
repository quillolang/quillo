package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"slices"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/gorilla/websocket"
	"github.com/quic-go/quic-go"
	"github.com/quic-go/quic-go/http3"
	"golang.org/x/net/http2"
)

type BenchResult struct {
	Case    string  `json:"case"`
	Proto   string  `json:"proto"`
	Target  string  `json:"target"`
	Reqs    int64   `json:"reqs"`
	Errors  int64   `json:"errors"`
	Sec     float64 `json:"sec"`
	RPS     float64 `json:"rps"`
	P50Ms   float64 `json:"p50_ms"`
	P95Ms   float64 `json:"p95_ms"`
	P99Ms   float64 `json:"p99_ms"`
}

func percentile(sorted []int64, p float64) float64 {
	if len(sorted) == 0 {
		return 0
	}
	idx := int(float64(len(sorted)-1) * p)
	return float64(sorted[idx]) / 1e6
}

func runPool(name, proto, target string, workers int, n int, fn func(wid int) error) BenchResult {
	fmt.Fprintf(os.Stderr, "  [%s] %s (%d reqs, %d workers)... ", target, name, n, workers)
	// Warmup + fast fail if broken
	warm := min(workers*2, max(4, n/40))
	var wg sync.WaitGroup
	var wi atomic.Int64
	var warmOK atomic.Int64
	var warmErr atomic.Pointer[string]
	for w := 0; w < workers; w++ {
		wid := w
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				i := int(wi.Add(1)) - 1
				if i >= warm {
					return
				}
				if err := fn(wid); err == nil {
					warmOK.Add(1)
				} else if warmErr.Load() == nil {
					s := err.Error()
					warmErr.CompareAndSwap(nil, &s)
				}
			}
		}()
	}
	wg.Wait()
	if warmOK.Load() == 0 {
		msg := "all warmup requests failed"
		if p := warmErr.Load(); p != nil {
			msg = *p
		}
		fmt.Fprintf(os.Stderr, "FAILED (%s)\n", msg)
		return BenchResult{Case: name, Proto: proto, Target: target, Reqs: 0, Errors: int64(n)}
	}

	lats := make([][]int64, workers)
	for i := range lats {
		lats[i] = make([]int64, 0, n/workers+16)
	}
	var idx atomic.Int64
	var errs atomic.Int64
	var ok atomic.Int64

	t0 := time.Now()
	for w := 0; w < workers; w++ {
		wid := w
		wg.Add(1)
		go func() {
			defer wg.Done()
			local := lats[wid]
			for {
				i := int(idx.Add(1)) - 1
				if i >= n {
					break
				}
				s := time.Now()
				if err := fn(wid); err != nil {
					errs.Add(1)
				} else {
					ok.Add(1)
					local = append(local, time.Since(s).Nanoseconds())
				}
			}
			lats[wid] = local
		}()
	}
	wg.Wait()
	sec := time.Since(t0).Seconds()

	all := make([]int64, 0, n)
	for _, s := range lats {
		all = append(all, s...)
	}
	slices.Sort(all)

	cnt := ok.Load()
	rps := float64(cnt) / sec
	fmt.Fprintf(os.Stderr, "%.0f req/s (%d errs)\n", rps, errs.Load())
	return BenchResult{
		Case:   name,
		Proto:  proto,
		Target: target,
		Reqs:   cnt,
		Errors: errs.Load(),
		Sec:    sec,
		RPS:    rps,
		P50Ms:  percentile(all, 0.50),
		P95Ms:  percentile(all, 0.95),
		P99Ms:  percentile(all, 0.99),
	}
}

func loadCA(caPath string) *x509.CertPool {
	pem, err := os.ReadFile(caPath)
	if err != nil {
		panic(err)
	}
	pool := x509.NewCertPool()
	if !pool.AppendCertsFromPEM(pem) {
		panic("failed to parse CA PEM")
	}
	return pool
}

func mustOK(resp *http.Response, err error) ([]byte, error) {
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	b, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode != 200 {
		return nil, fmt.Errorf("status %d", resp.StatusCode)
	}
	return b, nil
}

func main() {
	target := flag.String("target", "quillo", "label: quillo or go")
	httpBase := flag.String("http", "", "http://127.0.0.1:port")
	httpsBase := flag.String("https", "", "https://127.0.0.1:port")
	udpAddr := flag.String("udp", "", "127.0.0.1:port")
	caFile := flag.String("ca", "", "CA PEM path")
	wsMode := flag.String("wsmode", "quillo", "quillo or go")
	workers := flag.Int("workers", 32, "concurrent workers")
	only := flag.String("only", "", "comma-separated case filter")
	flag.Parse()

	ca := loadCA(*caFile)
	want := map[string]bool{}
	if *only != "" {
		for _, c := range strings.Split(*only, ",") {
			want[strings.TrimSpace(c)] = true
		}
	}
	runCase := func(name string) bool { return len(want) == 0 || want[name] }

	// Plain HTTP/1.1 client
	h1Client := &http.Client{
		Transport: &http.Transport{
			MaxIdleConns:        *workers * 2,
			MaxIdleConnsPerHost: *workers * 2,
			DisableCompression:  true,
		},
		Timeout: 10 * time.Second,
	}

	// HTTPS HTTP/1.1 ALPN client
	httpsH1Client := &http.Client{
		Transport: &http.Transport{
			TLSClientConfig: &tls.Config{
				RootCAs:            ca,
				NextProtos:         []string{"http/1.1"},
				ClientSessionCache: tls.NewLRUClientSessionCache(256),
			},
			ForceAttemptHTTP2:   false,
			MaxIdleConns:        *workers * 2,
			MaxIdleConnsPerHost: *workers * 2,
			DisableCompression:  true,
		},
		Timeout: 10 * time.Second,
	}

	// HTTPS HTTP/2 client
	h2Tr := &http2.Transport{
		TLSClientConfig: &tls.Config{
			RootCAs:            ca,
			NextProtos:         []string{"h2"},
			ClientSessionCache: tls.NewLRUClientSessionCache(256),
		},
		DisableCompression: true,
	}
	httpsH2Client := &http.Client{Transport: h2Tr, Timeout: 10 * time.Second}

	// HTTP/2 cleartext (h2c prior knowledge) client
	h2cTr := &http2.Transport{
		AllowHTTP:          true,
		DisableCompression: true,
		DialTLSContext: func(ctx context.Context, network, addr string, _ *tls.Config) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, network, addr)
		},
	}
	h2cClient := &http.Client{Transport: h2cTr, Timeout: 10 * time.Second}

	// HTTP/3 client
	h3Tr := &http3.Transport{
		TLSClientConfig: &tls.Config{
			RootCAs:            ca,
			NextProtos:         []string{http3.NextProtoH3},
			ClientSessionCache: tls.NewLRUClientSessionCache(256),
		},
		QUICConfig: &quic.Config{
			MaxIdleTimeout: 30 * time.Second,
		},
		DisableCompression: true,
	}
	defer h3Tr.Close()
	h3Client := &http.Client{Transport: h3Tr, Timeout: 10 * time.Second}

	var results []BenchResult

	if runCase("http1_json") {
		r := runPool("http1_json", "HTTP/1.1", *target, *workers, 20000, func(_ int) error {
			_, err := mustOK(h1Client.Get(*httpBase + "/json"))
			return err
		})
		results = append(results, r)
	}

	if runCase("https_h1_json") {
		r := runPool("https_h1_json", "HTTPS/1.1", *target, *workers, 20000, func(_ int) error {
			_, err := mustOK(httpsH1Client.Get(*httpsBase + "/json"))
			return err
		})
		results = append(results, r)
	}

	if runCase("https_h2_json") {
		r := runPool("https_h2_json", "HTTP/2", *target, *workers, 20000, func(_ int) error {
			_, err := mustOK(httpsH2Client.Get(*httpsBase + "/json"))
			return err
		})
		results = append(results, r)
	}

	if runCase("h2c_json") {
		r := runPool("h2c_json", "h2c", *target, *workers, 20000, func(_ int) error {
			_, err := mustOK(h2cClient.Get(*httpBase + "/json"))
			return err
		})
		results = append(results, r)
	}

	if runCase("h2_trailers_echo") {
		payload := []byte(`{"ping":"bench-protocol-payload","n":42}`)
		r := runPool("h2_trailers_echo", "H2+Trailers", *target, *workers, 10000, func(_ int) error {
			resp, err := httpsH2Client.Post(*httpsBase+"/echo", "application/json", bytes.NewReader(payload))
			if _, err2 := mustOK(resp, err); err2 != nil {
				return err2
			}
			if resp.Trailer.Get("x-len") == "" {
				return fmt.Errorf("missing trailer x-len")
			}
			return nil
		})
		results = append(results, r)
	}

	if runCase("h2_stream_ndjson") {
		r := runPool("h2_stream_ndjson", "H2 Stream", *target, *workers, 6000, func(_ int) error {
			resp, err := httpsH2Client.Get(*httpsBase + "/stream")
			b, err := mustOK(resp, err)
			if err != nil {
				return err
			}
			if strings.Count(string(b), "\n") < 10 || resp.Trailer.Get("x-stream-done") != "true" {
				return fmt.Errorf("incomplete stream or missing trailer")
			}
			return nil
		})
		results = append(results, r)
	}

	if runCase("http3_json") {
		r := runPool("http3_json", "HTTP/3", *target, *workers, 15000, func(_ int) error {
			_, err := mustOK(h3Client.Get(*httpsBase + "/json"))
			return err
		})
		results = append(results, r)
	}

	if runCase("http3_stream") {
		r := runPool("http3_stream", "H3 Stream", *target, *workers, 5000, func(_ int) error {
			resp, err := h3Client.Get(*httpsBase + "/stream")
			b, err := mustOK(resp, err)
			if err != nil {
				return err
			}
			if strings.Count(string(b), "\n") < 10 || resp.Trailer.Get("x-stream-done") != "true" {
				return fmt.Errorf("incomplete h3 stream or missing trailer")
			}
			return nil
		})
		results = append(results, r)
	}

	if runCase("sse_events") {
		r := runPool("sse_events", "SSE", *target, *workers, 5000, func(_ int) error {
			resp, err := httpsH2Client.Get(*httpsBase + "/sse")
			if err != nil {
				return err
			}
			defer resp.Body.Close()
			if resp.StatusCode != 200 {
				return fmt.Errorf("status %d", resp.StatusCode)
			}
			sc := bufio.NewScanner(resp.Body)
			events := 0
			for sc.Scan() {
				if strings.HasPrefix(sc.Text(), "data:") {
					events++
				}
			}
			if events < 10 {
				return fmt.Errorf("got %d events", events)
			}
			return sc.Err()
		})
		results = append(results, r)
	}

	if runCase("udp_echo") && *udpAddr != "" {
		conns := make([]net.Conn, *workers)
		for i := range conns {
			c, err := net.Dial("udp", *udpAddr)
			if err != nil {
				panic(err)
			}
			conns[i] = c
		}
		defer func() {
			for _, c := range conns {
				_ = c.Close()
			}
		}()
		msg := []byte("ping-udp-bench-packet")
		r := runPool("udp_echo", "Raw UDP", *target, *workers, 15000, func(wid int) error {
			c := conns[wid]
			_ = c.SetDeadline(time.Now().Add(2 * time.Second))
			if _, err := c.Write(msg); err != nil {
				return err
			}
			var buf [256]byte
			n, err := c.Read(buf[:])
			if err != nil || n != len(msg) {
				return fmt.Errorf("udp echo mismatch: err=%v n=%d", err, n)
			}
			return nil
		})
		results = append(results, r)
	}

	if runCase("ws_echo") {
		wsWorkers := min(16, *workers)
		conns := make([]*websocket.Conn, wsWorkers)
		dialer := websocket.Dialer{
			TLSClientConfig: &tls.Config{RootCAs: ca},
		}
		wssURL := strings.Replace(*httpsBase, "https://", "wss://", 1)
		for i := range conns {
			hdr := http.Header{"Origin": {*httpsBase}}
			var wsURL string
			if *wsMode == "quillo" {
				resp, err := httpsH1Client.Post(*httpsBase+"/_quillo/wt-ticket", "application/json", nil)
				b, err := mustOK(resp, err)
				if err != nil {
					panic(err)
				}
				var tok struct {
					Ticket string `json:"ticket"`
				}
				if err := json.Unmarshal(b, &tok); err != nil {
					panic(err)
				}
				wsURL = wssURL + "/_quillo/wt?t=" + tok.Ticket
			} else {
				wsURL = wssURL + "/ws"
			}
			c, _, err := dialer.Dial(wsURL, hdr)
			if err != nil {
				panic(fmt.Sprintf("ws dial %s: %v", wsURL, err))
			}
			if *wsMode == "quillo" {
				if err := c.WriteMessage(websocket.TextMessage, []byte(`["j","bench"]`)); err != nil {
					panic(err)
				}
				// Wait for join ack if any
				_ = c.SetReadDeadline(time.Now().Add(200 * time.Millisecond))
				_, _, _ = c.ReadMessage()
				_ = c.SetReadDeadline(time.Time{})
			}
			conns[i] = c
		}
		defer func() {
			for _, c := range conns {
				_ = c.Close()
			}
		}()
		payload := []byte(`["m","bench",{"ping":1}]`)
		r := runPool("ws_echo", "WebSocket", *target, wsWorkers, 8000, func(wid int) error {
			c := conns[wid]
			_ = c.SetWriteDeadline(time.Now().Add(2 * time.Second))
			if err := c.WriteMessage(websocket.TextMessage, payload); err != nil {
				return err
			}
			_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
			_, _, err := c.ReadMessage()
			return err
		})
		results = append(results, r)
	}

	out, _ := json.MarshalIndent(results, "", "  ")
	fmt.Println(string(out))
}
