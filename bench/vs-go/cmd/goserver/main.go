package main

import (
	"crypto/tls"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strconv"
	"syscall"
	"time"

	"github.com/gorilla/websocket"
	"github.com/quic-go/quic-go"
	"github.com/quic-go/quic-go/http3"
)

type jsonResp struct {
	Ok    bool   `json:"ok"`
	Proto string `json:"proto"`
	Msg   string `json:"msg"`
}

type echoResp struct {
	Proto string `json:"proto"`
	N     string `json:"n"`
}

type chunkItem struct {
	Chunk int  `json:"chunk"`
	Ok    bool `json:"ok"`
}

var wsUpgrader = websocket.Upgrader{
	CheckOrigin: func(r *http.Request) bool { return true },
}

func makeHandler(h3Port int, withAltSvc bool) http.Handler {
	mux := http.NewServeMux()
	altSvc := fmt.Sprintf(`h3=":%d"; ma=86400`, h3Port)

	addCommon := func(w http.ResponseWriter) {
		if withAltSvc {
			w.Header().Set("Alt-Svc", altSvc)
		}
	}

	mux.HandleFunc("GET /health", func(w http.ResponseWriter, r *http.Request) {
		addCommon(w)
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"ok":true}`))
	})

	mux.HandleFunc("GET /json", func(w http.ResponseWriter, r *http.Request) {
		addCommon(w)
		w.Header().Set("Content-Type", "application/json")
		b, _ := json.Marshal(jsonResp{Ok: true, Proto: r.Proto, Msg: "hello"})
		_, _ = w.Write(b)
	})

	mux.HandleFunc("POST /echo", func(w http.ResponseWriter, r *http.Request) {
		addCommon(w)
		body, err := io.ReadAll(io.LimitReader(r.Body, 1<<20))
		if err != nil {
			http.Error(w, "bad body", http.StatusBadRequest)
			return
		}
		n := strconv.Itoa(len(body))
		w.Header().Add("Trailer", "x-proto")
		w.Header().Add("Trailer", "x-len")
		w.Header().Set("Content-Type", "application/json")
		b, _ := json.Marshal(echoResp{Proto: r.Proto, N: n})
		_, _ = w.Write(b)
		w.Header().Set("x-proto", r.Proto)
		w.Header().Set("x-len", n)
	})

	mux.HandleFunc("GET /stream", func(w http.ResponseWriter, r *http.Request) {
		addCommon(w)
		w.Header().Add("Trailer", "x-stream-done")
		w.Header().Add("Trailer", "x-chunks")
		w.Header().Set("Content-Type", "application/x-ndjson")
		flusher, _ := w.(http.Flusher)
		for i := 1; i <= 10; i++ {
			b, _ := json.Marshal(chunkItem{Chunk: i, Ok: true})
			_, _ = w.Write(append(b, '\n'))
		}
		if flusher != nil {
			flusher.Flush()
		}
		w.Header().Set("x-stream-done", "true")
		w.Header().Set("x-chunks", "10")
	})

	mux.HandleFunc("GET /sse", func(w http.ResponseWriter, r *http.Request) {
		addCommon(w)
		w.Header().Set("Content-Type", "text/event-stream; charset=utf-8")
		w.Header().Set("Cache-Control", "no-cache")
		flusher, _ := w.(http.Flusher)
		for i := 1; i <= 10; i++ {
			_, _ = fmt.Fprintf(w, "event: tick\ndata: {\"seq\":%d}\n\n", i)
		}
		if flusher != nil {
			flusher.Flush()
		}
	})

	mux.HandleFunc("GET /ws", func(w http.ResponseWriter, r *http.Request) {
		conn, err := wsUpgrader.Upgrade(w, r, nil)
		if err != nil {
			return
		}
		defer conn.Close()
		for {
			mt, msg, err := conn.ReadMessage()
			if err != nil {
				return
			}
			if err := conn.WriteMessage(mt, msg); err != nil {
				return
			}
		}
	})

	return mux
}

func main() {
	httpAddr := flag.String("http", "127.0.0.1:18080", "plain HTTP + h2c address")
	httpsAddr := flag.String("https", "127.0.0.1:18443", "HTTPS + HTTP/2 + HTTP/3 address")
	udpAddr := flag.String("udp", "127.0.0.1:19445", "UDP echo address")
	certFile := flag.String("cert", "", "TLS certificate PEM")
	keyFile := flag.String("key", "", "TLS private key PEM")
	flag.Parse()

	_, portStr, err := net.SplitHostPort(*httpsAddr)
	if err != nil {
		log.Fatalf("bad https addr: %v", err)
	}
	httpsPort, _ := strconv.Atoi(portStr)

	plainProtos := new(http.Protocols)
	plainProtos.SetHTTP1(true)
	plainProtos.SetUnencryptedHTTP2(true)

	plainSrv := &http.Server{
		Addr:              *httpAddr,
		Handler:           makeHandler(httpsPort, false),
		Protocols:         plainProtos,
		ReadHeaderTimeout: 10 * time.Second,
	}

	tlsCert, err := tls.LoadX509KeyPair(*certFile, *keyFile)
	if err != nil {
		log.Fatalf("load cert: %v", err)
	}

	tlsCfg := &tls.Config{
		Certificates: []tls.Certificate{tlsCert},
		MinVersion:   tls.VersionTLS12,
		NextProtos:   []string{"h2", "http/1.1"},
	}

	tlsProtos := new(http.Protocols)
	tlsProtos.SetHTTP1(true)
	tlsProtos.SetHTTP2(true)

	tlsSrv := &http.Server{
		Addr:              *httpsAddr,
		Handler:           makeHandler(httpsPort, true),
		TLSConfig:         tlsCfg,
		Protocols:         tlsProtos,
		ReadHeaderTimeout: 10 * time.Second,
	}

	h3TLS := &tls.Config{
		Certificates: []tls.Certificate{tlsCert},
		MinVersion:   tls.VersionTLS13,
		NextProtos:   []string{http3.NextProtoH3},
	}
	h3Srv := &http3.Server{
		Addr:      *httpsAddr,
		TLSConfig: h3TLS,
		QUICConfig: &quic.Config{
			MaxIncomingStreams:    256,
			MaxIncomingUniStreams: 64,
			MaxIdleTimeout:        30 * time.Second,
			KeepAlivePeriod:       5 * time.Second,
		},
		Handler: makeHandler(httpsPort, false),
	}

	plainLn, err := net.Listen("tcp", *httpAddr)
	if err != nil {
		log.Fatalf("listen http: %v", err)
	}
	tlsLn, err := tls.Listen("tcp", *httpsAddr, tlsCfg)
	if err != nil {
		log.Fatalf("listen https: %v", err)
	}
	udpConn, err := net.ListenPacket("udp", *udpAddr)
	if err != nil {
		log.Fatalf("listen udp: %v", err)
	}

	go func() { _ = plainSrv.Serve(plainLn) }()
	go func() { _ = tlsSrv.Serve(tlsLn) }()
	go func() { _ = h3Srv.ListenAndServe() }()
	go func() {
		buf := make([]byte, 2048)
		for {
			n, peer, err := udpConn.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = udpConn.WriteTo(buf[:n], peer)
		}
	}()

	fmt.Println("READY")
	sig := make(chan os.Signal, 1)
	signal.Notify(sig, syscall.SIGINT, syscall.SIGTERM)
	<-sig
	_ = plainSrv.Close()
	_ = tlsSrv.Close()
	_ = h3Srv.Close()
	_ = udpConn.Close()
}
