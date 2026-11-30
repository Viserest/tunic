# Tunic

One executable, many optional parts, all of them nodes of a distributed mesh. Use it as a binary (`apps/tunic`) configured by command line, `tunic.toml` or environment variables, or as a Rust library where you add your own routes, tables, features and database scopes.

"Feature" in this project means a switchable part of the application (drive, calendar, hpc.worker, ...). It has nothing to do with cargo features.

```
cargo build --release -p tunic-app        # target/release/tunic
tunic --help                              # every setting, its default and its env name
tunic --list-features
tunic                                     # http on :8080 with the default features, data in ./data
```

On first start an administrator is created (`user.admin-name`, default `admin`). If `user.admin-password` / `TUNIC_USER_ADMIN_PASSWORD` is not set, a password is generated and printed once.

## Features

| Feature | Default | What it does |
|---|---|---|
| `user` | on | accounts, login sessions (cookie `session_id` or Bearer), PBKDF2-HMAC-SHA256 hashes, lockout after repeated failures, admin user management |
| `drive` | on | files on disk + metadata in the database; owners, folders, sharing (commenter < viewer < editor < owner, inherited down folders), quota; downloads are sandboxed (`nosniff`, CSP sandbox, html/svg never inline) |
| `calendar` | on | events and contacts per user, range queries, iCalendar (`.ics`) export |
| `media` | on | media libraries: a directory *is* the library (`media.libraries.movies = "movies:/srv/movies"`), scanned into items, Range streaming, a Netflix-style web UI and a **subset** of the Jellyfin API (untested against real Jellyfin clients) |
| `food` | on | ingredients, meals, daily intake, workouts, daily summary |
| `intelligence` | on | non-LLM maths: evaluate, differentiate (symbolic), integrate, limits, forms (geometry, trigonometry, algebra, series), a formula library solved for any unknown, and quantities with units (`5_meter / 2_second` -> `2.5_meter|second`; `.` multiplies, `\|` divides, `^` powers; dimensions are checked) |
| `messages` | on | group chat; `POST /message/ingest/:source` (bearer token) for bridges; line-based TCP relay for bots; `Bridge` trait for outgoing delivery |
| `hpc.scheduler` | off | job/batch queue with leases, retries and reduce (sum/min/max/concat), dashboard and job API (admin only) |
| `hpc.worker` | off | pulls jobs from a scheduler over the mesh; runs on nodes **without** an open port |

Besides features every executable has three core parts:

* **router** (`router.*`): Http/1.x, Gopher and Gemini on any port, free-form hierarchical route *tags* (`calendar/public`, `calendar/authed`, `calendar/apis`, `admin`, ...) with per-tag network access rules, virtual hosts and a reverse proxy.
* **database** (`database.*`): scoped storage (memory, filesystem, or a remote database server), optionally *served* to other nodes over TCP, with scope-limited tokens.
* **p2p** (`p2p.*`): the mesh. Every node has an **optional** port. At least one node of a mesh has a port; every other node needs `--join <address of any node>`. Nodes gossip peers and roles and call each other's services.

## Configuration

Sources, lowest to highest priority: defaults → environment (`TUNIC_ROUTER_PROTOCOLS_HTTP`, `.` and `-` become `_`) → `tunic.toml` (`--config file`, `TUNIC_CONFIG`, or `./tunic.toml`) → command line. Unknown keys and wrong types are errors, not silently ignored. `tunic --print-config` shows the result (secrets hidden).

Command line: `--router.protocols.http 9000`, `--enable drive`, `--disable food`, `--join host:7000` (repeatable), `--router.reverse-proxy.example.com localhost:2455`, `--set key=value`, `--print-config`, `--list-features`.

See [`examples/tunic.example.toml`](examples/tunic.example.toml) for a commented file:

```toml
[router]
enabled = true

[router.protocols]       # true = default port, false = off, number = that port
http = 80
gopher = 70

[router.tags]
all = true               # false: serve only `enabled`
# enabled = ["calendar/public", "user/*"]

[router.access]          # most specific pattern wins; no rule = open
admin = "10.1.0.0/16"    # also covers every `<feature>/admin` tag
"calendar/apis" = "0.0.0.0"


[router.reverse-proxy]
"example.com" = "localhost:2455"

[database]
enabled = true           # serve this node's data on port 54000
port = 54000
token = "change-me"      # required when binding to anything but 127.0.0.1
```

Route tags are free-form and hierarchical. A route (or a whole router, in a library) carries one tag; each built-in feature uses `<feature>/public|authed|apis|admin` style tags. A pattern matches a tag and everything below it (`calendar` = `calendar/public` + `calendar/apis`), and `*` matches one segment (`*/admin`). One server can therefore run only some tags: `--router.tags.all false --router.tags.enabled calendar/public,calendar/authed`, while another runs `calendar/apis`. In a library use `Router::tag` (one route), `tagged` (untagged routes) and `scoped` (prefix every tag).

Safe defaults: `admin`, `*/admin`, `internal` and `*/internal` routes only answer on loopback until `router.access.admin` (or the full tag) says otherwise; the database server binds to 127.0.0.1 and refuses to listen publicly without a token.

### Database modes

`database.mode = memory | fs | remote | mesh` (default `fs`, in `<data.dir>/db`). `remote` needs `database.connect` (and `database.token`). `mesh` sends database traffic over the p2p mesh to any peer that runs with `database.mesh = true` (no separate database port or address to configure). `database.route` sends scope prefixes to other servers (`hpc = "TOKEN@server6:54000"`), so one node can use several databases at once.

Distribution (`database.strategy`, with extra servers in `database.peers`):

* `single`: the default.
* `mirror`: every write goes to every server, reads use the first server that answers (a server that is down is skipped on write).
* `shard`: documents are split over the servers by a hash of `scope/collection/id`; listings merge all shards, so a down shard fails a listing.

`database.cache-secs = N` caches reads for N seconds; a write through the same node invalidates at once, a change made by another node shows up after N seconds. Hierarchy lookups (db1 -> db2 -> db3 until found), time-of-day and location prefetching from the TODO are **not** built.

Storage: the filesystem backend writes an append-only *binary* log (`<collection>.tlog`) and database connections use the same binary value encoding; json is only used at the http edge. A `.jsonl` log from an older version is converted on first read (and kept as `.jsonl.old`).

### Records: `tunic_allow`, `tunic_event`, `tunic_version`

```rust
#[derive(Clone, Record)]
struct Account {
    #[tunic_allow(r)]                      // list/create/read/update/delete, or letters l c r u d
    id: Uuid,
    #[tunic_allow(cru)]
    name: String,
    #[tunic_allow(none)]
    #[tunic_event(on_c(true))]             // value, `fn()` name, or `|current: Value| ..` closure
    active: bool,
    #[tunic(allow(cu), event(on_cu(|v| hash(v))))]   // #[tunic(..)] is the long spelling
    password: String,
    #[tunic_version(v1:c, v3:u(|old: String| Ok(old.len() as u64)))]
    size: u64,
}
```

* `tunic_allow` decides which fields the generic CRUD routes accept (`c`, `u`) and show (`l`, `r`).
* `tunic_event` hooks `on_c`/`on_u` (and `on_cu`...) run on create/update through the CRUD routes. `on_d`, `on_l` and `on_r` are parsed and exposed via `Record::apply_event` but nothing calls them automatically.
* `tunic_version`: the newest `vN` is `Record::VERSION`; tables stamp `_v` and run the `vN:u(old -> Result<new, String>)` conversion when an older document is read. `vN:c(OldType)` and `vN:d` are accepted and documented but only `u` conversions are executed.

### Cluster scope

`hpc.cluster = "name"` on both the scheduler and its workers keeps several HPC clusters apart on one mesh: a worker only claims from schedulers of its own cluster.

## Distributed layouts

* [`examples/multi-app-one-database.md`](examples/multi-app-one-database.md): several applications and one database server.
* [`examples/hpc-cluster.md`](examples/hpc-cluster.md): a scheduler dashboard, workers and two databases. Workers are pull-based, so they need no open port; adding another worker is `tunic --enable hpc.worker --join <any node>`.

The HPC layer was verified end to end both in-process (three passive worker nodes counting primes below 2,000,000, = 148933) and as separate release-binary processes.

## As a library

```rust
use tunic::{App, Value};
use tunic::database::{Record, Uuid};
use tunic::router::{Request, Response, Router};

#[derive(Clone, Debug, PartialEq, Record)]
struct Note { id: Uuid, owner: Uuid, text: String }
impl tunic::user::Owned for Note { fn owner(&self) -> Uuid { self.owner } }

fn main() {
    let running = App::new()                                   // all built-in features
        .disable("food")                                       // change what is enabled
        .users("my-app/accounts")                              // scope that holds accounts
        .files("my-app/files")                                 // scope that holds file metadata
        .table::<Note>("my-app/notes", "/notes")               // your own per-user table + CRUD routes
        .router(Router::new()                                  // your own routes (served before built-ins)
            .get("/ping", |_: &Request| Response::text("pong"))
            .tagged("public"))
        .on_start("hello", |ctx| {                             // or a whole feature
            let db = ctx.scope("my-app/hello")?;               // a scope is always required
            ctx.link("Hello", "/hello");
            let _ = db;
            Ok(())
        })
        .default_value("router.protocols.http", Value::Int(9000))
        .start()
        .unwrap();
    running.wait();
}
```

This example is built from `crates/tunic/examples/library.rs`.

* The root `Database` has **no** data access: `db.scope("a/b")` is required for every read and write, and remote tokens can be limited to a scope.
* Implement `tunic::Feature` for reusable features: name (= config section), options, `requires()`, `start(ctx)`. `App::empty()` starts with none.
* `App::database(db)` supplies your own database, `App::tasks(registry)` your own HPC job kinds, `App::acceptor("https" | "gemini", acceptor)` a TLS implementation.
* Every account and record operation by an administrator may name `?user=<uuid>` to act on that user's data; ordinary users can only act on their own (LCRUD).
* `Running::get::<Users>()` etc. return the services features published; `Running::addr("http")` returns bound addresses.

## Crates

```
apps/tunic       Executable: tunic::cli::main_with(App::new())
crates/utils     uuid, sha256/hmac, PBKDF2 passwords, json + toml-subset parser, network rules, shutdown
crates/element   page building blocks (section, table, code, text, link), 12-column grid, html/gemtext/text output
crates/router    Http/1.x, Gopher, Gemini; routing, tags, access policy, virtual hosts, reverse proxy
crates/database  scoped storage, #[derive(Record)], tables, memory/fs/remote/routed backends, database server
crates/proc_macros  derive(Record) (hand-written, no syn/quote)
crates/user | drive | calendar | food | intelligence | media | messages
crates/p2p       mesh node: optional port, join list, gossip, roles, services, dashboard
crates/hpc       scheduler, worker, built-in tasks, dashboard/API
crates/tunic     configuration, features, App builder, CLI
```

## Not built (honest list)

* **No TLS, so no rustls.** You allowed rustls, but this build environment has no crate registry and no network, so it could not be fetched, vendored or compiled; it was tried once and not retried. `https` and Gemini (which requires TLS) are implemented as protocol codecs behind an `Acceptor` trait; starting them without an acceptor is an error that says so. Terminate TLS in front (a reverse proxy) or supply an acceptor.
* **HTTP/2 and HTTP/3** are not implemented; only HTTP/1.x.
* **P2P traffic is not encrypted**; it is plain TCP with an optional shared secret (`p2p.token`). Run it on a private network or tunnel. There is no Tor node or I2P router.
* **Tor, I2P** are not implemented.
* **Messages**: no native XMPP, Signal, SimpleX, Teams, WhatsApp or Snapchat. What exists: the ingest endpoint, the relay protocol and the `Bridge` trait, which are the places such bridges plug in.
* **Database protocols**: only the custom binary protocol. No SQL, FTP, rsync, LDAP.
* **Jellyfin**: only the endpoints listed in `crates/media/src/jellyfin.rs`; real clients were not available to test with.
* **Database caching** is the "just searched" kind only.
* **Passwords** use PBKDF2-HMAC-SHA256, not argon2, because the project is built with the standard library only.
* The README's `Artist/Album/Song` generated-lookups idea is not implemented; `#[derive(Record)]` gives typed records and tables, with relations expressed as ids.
* Everything is dependency-free (std only) because the build environment had no network access, so the original async/tokio stack was not used. Servers are thread-per-connection with limits, not an async runtime.

## Tests

`cargo test --offline --workspace` (196 tests): unit tests per crate, protocol tests over real sockets, a multi-node HPC cluster, remote and routed databases, and whole-app tests for config priority, feature switching, reverse proxy, access rules and library use.

License: GPL-2.0-only (see LICENSE).
