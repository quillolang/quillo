create table if not exists probes (
    id integer primary key autoincrement,
    created_at integer not null,
    name text not null,
    requested text not null,
    wire_protocol text not null,
    scheme text not null,
    status integer not null,
    ok integer not null,
    alt_svc text not null,
    trailers_json text not null,
    latency_ms integer not null,
    detail text not null
);

create table if not exists udp_log (
    id integer primary key autoincrement,
    received_at integer not null,
    sender text not null,
    payload text not null,
    ack text not null
);
