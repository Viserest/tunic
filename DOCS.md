
# Tunic

## Binary Crates

### tunic-client
### tunic-daemon

## Internal Crates

### tunic
Provides:
```text
app:       App, Inst, Running.
cli:       Command line interface.
features:  All features are gathered here.
routes:    Reply, Route, Router. Probably removable.
runtime:   Start function.
```

### tunic-core
Provides:
```text
lib: features function which publishes all internal features.
```
#### tunic-utils
COMPILE OPTION: PASSWORD_ITERATIONS = 120_000 by default.

Provides:
```text
RUNNING
  feature:   FeatureTrait that each coded feature must provide.
  config:    Read configuration using env vars, tunic.toml, or command line.
  context:   The runtime handed to every feature: config, shutdown signal, service registry, 
               and threads to join when the application stops.
  shutdown:  Shutdown signal shared by every long-running thread.
UTILS
  lib:       Unix timestamp, random bytes, lock mutex.
  net:       NetworkRule which uses CIDR Notation and port. 
               Example: "10.100.0.0/16:8000" is any ip between 10.100.0.0 - 10.100.255.255 at port 8000.
  password:  Salted, iterated password hashing (PBKDF2-HMAC-SHA256).
  sha256:    SHA-256 (FIPS 180-4) and HMAC-SHA-256.
  uuid:      UUID 128-bit identifier.
FORMATS
  bin:       Compact binary form of Value used for database files and database connections.
  json:      Minimal JSON value, parser and serializer. Also the in-memory form of parsed TOML.
  text:      Small text helpers: hex, percent-encoding, html escaping, email check.
  toml:      Parser for the practical subset of TOML used by "tunic.toml".
```
#### tunic-element
Note: This builds the element tree using header(1-6), text, link, button, input, form, table, list, code, image, group.
        Then Binary Client or Node (if router-ui is enabled) converts from element tree to target.

Provides:
```text
lib:      
target:   Any target for ui (linux, windows, macos, ios, android, web-html, web-gemini, web-gopher, web-cre).
page:     A full html page.
element:  Building blocks of a page for any device (phone, desktop, web, gemini, gopher).
short:    Shorthand functions or dec. macro for creating elements.
```
#### tunic-node
Config
```toml
node.enabled = true # Without this nodes cannot connect to each other
node.name = "nodeA"
node.token = "very large string used to verify the connecting node at least may be able to connect"
node.bind = "0.0.0.0:35000"
# How a connection between nodes can be made.
# 
# Port-Forward: Simplest and direct but requires access to the router.
# Outbound Presistent Connection: Nodes behind a NAT contact a public server and setup a UDP stream. To transceive the packet must go through the public server and UDP stream.
node.schema = "port-forward | opc"
node.identity-file = "<data-dir>/node.key"
node.peers-file = "<data-dir>/peers.json"
node.join = "10.100.0.1:35000" # A list of strings or a string to try to connect to
node.ping-interval = 5 # X seconds it pings all peers.
node.rate-limit.rps = 100 # X requests/second. Over this will rate limit.
node.rate-limit.timeout = 2 # Timeout for X seconds.
```

Provides
```text
RUNNING
  dashboard:  Dashboard ui and api, used by feature.
    UI ROUTES
      GET  /      - "node/admin/ui": 
      POST /join  - "node/admin/ui": 
    API ROUTES
      GET  /peers - "node/admin/api": Json response of self and peers
      GET  /self  - "node/admin/api": Json response of self
      POST /join  - "node/admin/api": Json response of id and name
  feature:    FeatureTrait
NODE
  lib:        ContextNode
  identity:   This might be a recreation of identity, maybe not? Probably removable.
  mesh:       NodeConfig, PeerInfo, Peer, State, Node,
  payload:    Payloads: Call, Hello, PeerEntry, Welcome, RouterRequest, RouterResponse, FileTransfer.
  secure:     Secure the payload.
  transport:  Tcp with connections that stay open.
  tunnel:     RouteTunnel which sends the request to a peer that announced the route. Probably removable.
```
#### tunic-router
Config:
```toml
router.enabled = true

router.reverse-proxy = { "example.com" = "localhost:8080" }

# Which router scopes will be active
router.scopes = ["*", "*/admin"]

# Example: Access to any admin scope is restricted to loopback only
router.restrict = { "*/admin" = "127.0.0.0/8" }

# Normal route limits
router.max-header-bytes   = 64 * 1024
router.max-body-bytes     = 64 * 1024 * 1024
router.max-connections    = 1024
router.request-timeout    = 30 # X seconds allowed to receive once complete request once its first byte is received.
router.keep-alive-timeout = 15 # X seconds to keep an idle keep-alive connection held open.

# Route tunneling limits
router.tunnel.enabled = true
router.tunnel.max-header-bytes   = 64 * 1024
router.tunnel.max-body-bytes     = 64 * 1024 * 1024
router.tunnel.max-connections    = 1024
router.tunnel.request-timeout    = 30 # X seconds allowed to receive once complete request once its first byte is received.
router.tunnel.keep-alive-timeout = 15 # X seconds to keep an idle keep-alive connection held open.

# Http(s) protocol
router.protocol.http.enabled = true
router.protocol.http.bind = "0.0.0.0:80"
router.protocol.http.versions = ["1.0", "1.1", "2", "3"]
router.protocol.https.enabled = true
router.protocol.https.bind = "0.0.0.0:443"
router.protocol.https.versions = ["1.0", "1.1", "2", "3"]
# Gemini protocol
router.protocol.gemini.enabled = true
router.protocol.gemini.bind = "0.0.0.0:1965"
# Gopher protocol
router.protocol.gopher.enabled = true
router.protocol.gopher.bind = "0.0.0.0:70"
# CRE protocol
router.protocol.cre.enabled = true
router.protocol.cre.bind = "0.0.0.0:35000"
```

Provides:
```text
feature:      FeatureTrait is defined here. Will be moved.
UTILS
  core:       Protocol, Method, Headers, Request, Response.
  client:     Tiny blocking http/1.1 client. Used by reverse proxy.
  proxy:      Reverse Proxy
PROTOCOLS
  http:       Handles http (all versions) traffic.
  gemini:     Handles gemini traffic.
  gopher:     Handles gopher traffic.
ROUTER
  handler:    Route handle. Probably movable.
  route:      Route segments, Route, Policy, Router.
  dashboard:  Dashboard ui and api, used by serve.
    UI ROUTES
      GET /       - "router/admin/ui": 
      GET /policy - "router/admin/ui": 
    API ROUTES
      GET /routes - "router/admin/api": Json response of {component, method, path, tag}[]
      GET /stats  - "router/admin/api": Json response of {requests, tunneled, tunnel_errors, routes}
      GET /policy - "router/admin/api": Json response of {all_tags, tags, access}
      PUT /policy - "router/admin/api": Update all_tags, tags, or access
  serve:      Serve the router, FeatureTrait.
TUNNELING
  server:     This might be the other side of the tunnel? Probably removable.
  tunnel:     Tunnel request to node which can handle the request.
```

#### tunic-database
Config:
```toml
database.enabled = true

# Scope@Strategy:Schema@Token
# 
# Strategy: memory | fs | mirror | shard
# Schema: ACID | BASE
# Scope: App provided location for this resource
database.scopes = [
    "tunic/users@fs:acid@",
    "tunic/wallet/transactions@mirror:acid@",
    "tunic/posts@shard:base@",
]

# Example: Only allow from 10.100.0.0 to 10.100.255.255
database.restrict = { "*" = "10.100.0.0/16" }

# Prefixes with data-dir
database.storage-dir = "/db"
database.backup-dir = "/backups"

database.cache-duration = 0
database.backup-interval = 0

# Activate a connection for mysql
database.protocol.mysql.enabled = false
database.protocol.mysql.bind = "0.0.0.0:3306"
database.protocol.mysql.user = "user"
database.protocol.mysql.password = "user password"

# Activate a connection for postgres
database.protocol.postgres.enabled = false
database.protocol.postgres.bind = "0.0.0.0:5432"
database.protocol.postgres.user = "user"
database.protocol.postgres.password = "user password"

# Activate a connection for microsoft sql server
database.protocol.tds.enabled = false
database.protocol.tds.bind = "0.0.0.0:1433"
database.protocol.tds.user = "user"
database.protocol.tds.password = "user password"
```

Provides:
```text
MODE
  backend:     BackendTrait for each db mode, State, LocalBackend, RoutedBackend
  remote:      RemoteBackend
  distribute:  MirrorBackend, ShardedBackend, CachedBackend, CallBackend.
  backup:      Convert to json then save to file.
TABLE
  crud:        CrudOptions, crud fn for a Table with CrudOptions.
  field:       FieldValue
  record:      Record placed into a table
  table:       Table of records.
  wire:        Converts a value to binary, but this may be done using utils:bin, or something else. Probably removable.
UTILS
  error:       DbError.
  feature:     ContextDb, DbStats, Counting which wraps a Backend, FeatureTrait.
    UI ROUTES
      GET /        - "database/admin/ui": 
      GET /browse  - "database/admin/ui": 
      GET /config  - "database/admin/ui": 
      GET /backup  - "database/admin/ui": 
    API ROUTES
      GET /stats   - "database/admin/apis": Json response of {mode, reads, writes, deletes, lists, errors}
      GET /scopes  - "database/admin/apis": Json response of {scope, collection, documents}[]
      GET /backup  - "database/admin/apis": Json response of {documents, dir}
REMOVABLE
  scope:       Scope, Database
  server:      Tokens, DbServer
```

### Premade
Provides:
```text
lib: features function which publishes all internal features.
```
#### tunic-business
Provides:
```text
lib: features function which publishes all internal features.
```
##### tunic-business-hiring
Provides:
```text
lib:      Stage, Posting, Application, Hiring
feature:  ContextHiring, FeatureTrait
  UI ROUTES
    GET  /           - "hiring/ui": 
    GET  /apply      - "hiring/ui": 
    POST /apply      - "hiring/ui": 
    GET  /applicants - "hiring/admin/ui": 
  API ROUTES
    GET  /open                 - "hiring/api":       
    GET  /applications         - "hiring/admin/api": 
    POST /applications/paper   - "hiring/admin/api": 
    POST /applications/advance - "hiring/admin/api": 
    POST /applications/note    - "hiring/admin/api": 
    GET  /hired.csv            - "hiring/admin/api": 
    CRUD /postings             - "hiring/admin/api":  
```
##### tunic-business-store
Provides:
```text
lib:      Payments, Product, StockMove, Line, Sale, Store
feature:  ContextStore, FeatureTrait
  UI ROUTES
    GET  /          - "store/ui":       
    GET  /dashboard - "store/admin/ui": 
    GET  /register  - "store/admin/ui": 
  API ROUTES
    GET  /catalog       - "store/api":
    POST /stock         - "store/admin/api":
    POST /register/sale - "store/admin/api":
    POST /order         - "store/admin/api":
    GET  /analytics     - "store/admin/api":
    CRUD /products      - "store/admin/api":
```
#### tunic-education
Provides:
```text
lib: features function which publishes all internal features.
```
##### tunic-education-games
Provides:
```text
UTILS
  lib:        Status, GameState Trait
  feature:    ContextGames, FeatureTrait
  UI ROUTES
    GET  /             - "games/admin":
    POST /new          - "games/admin":
    GET  /play         - "games/admin":
    POST /play         - "games/admin":
    POST /join         - "games/admin":
    POST /resign       - "games/admin":
  API ROUTES
    GET  /kinds        - "games/apis": 
    GET  /list         - "games/apis": 
    GET  /open         - "games/apis": 
    POST /create       - "games/apis": 
    GET  /state        - "games/apis": 
    POST /move         - "games/apis": 
    GET  /hint         - "games/apis": 
    POST /join         - "games/apis": 
    POST /resign       - "games/apis": 
    POST /sudoku/solve - "games/apis": 
  rng:        XORShift64*
  store:      Engine, SavedGame, Games
GAMES
  checkers:   Provides the game of checkers.
  chess:      Provides the game of chess.
  hex:        Provides the game of hex (like Risk).
  solitaire:  Provides the game of klondike solitaire.
  sudoku:     Provides the game of sudoku.
  wordle:     Provides the game of wordle. 
```
##### tunic-education-hpc
Provides:
```text
UTILS
  lib: features function which publishes all internal features.
  feature: SchedulerFeature and WorkerFeature
  web: Router
  UI ROUTES
    GET  /hpc                 - "hpc/admin/ui":
  API ROUTES
    GET  /hpc/stats           - "hpc/admin/api":
    GET  /hpc/workers         - "hpc/admin/api":
    GET  /hpc/jobs            - "hpc/admin/api":
    POST /hpc/jobs            - "hpc/admin/api":
    GET  /hpc/jobs/:id        - "hpc/admin/api":
    POST /hpc/jobs/:id/cancel - "hpc/admin/api":
    GET  /hpc/batches         - "hpc/admin/api":
    POST /hpc/batches         - "hpc/admin/api":
    GET  /hpc/batches/:id     - "hpc/admin/api":
WORK
  job:        JobState, Job, Batch
  tasks:      TaskRegistry, example calculations
  worker:     WorkerConfig, Worker
  scheduler:  SchedulerConfig, WorkerInfo, Stats, Scheduler
```
##### tunic-education-intelligence
Provides:
```text
UTILS
  lib:       .
  feature:   ContextNlp, IntelligenceFeature, nlp_api and nlp_ui
  routes:    Router
  UI ROUTES
  API ROUTES
    ANY /intelligence/calc         - "intelligence/apis":
    ANY /intelligence/derive       - "intelligence/apis":
    ANY /intelligence/integrate    - "intelligence/apis":
    ANY /intelligence/limit        - "intelligence/apis":
    ANY /intelligence/units        - "intelligence/apis":
    ANY /intelligence/convert      - "intelligence/apis":
    ANY /intelligence/formulas     - "intelligence/apis":
    GET /intelligence/formulas/:id - "intelligence/apis":
    ANY /intelligence/solve        - "intelligence/apis":
    ANY /intelligence/rules        - "intelligence/apis":
    ANY /intelligence/series       - "intelligence/apis":
    ANY /intelligence/taylor       - "intelligence/apis":
    ANY /intelligence/series-sum   - "intelligence/apis":
    ANY /intelligence/trig         - "intelligence/apis":
    ANY /intelligence/quadratic    - "intelligence/apis":
    ANY /intelligence/roots        - "intelligence/apis":
    ANY /intelligence/geometry     - "intelligence/apis":
    GET /intelligence/forms        - "intelligence/apis":
CALC
  expr:      Expr, Tok, Parser
  forms:     .
  formulas:  .
  game:      .
  nlp:       .
  quantity:  .
  units:     .
```
#### tunic-health
Provides:
```text
lib: features function which publishes all internal features.
```
##### tunic-health-food
##### tunic-health-habits
##### tunic-health-workout
#### tunic-storage
Provides:
```text
lib: features function which publishes all internal features.
```
##### tunic-storage-docs
##### tunic-storage-drive
##### tunic-storage-media
#### tunic-user
Provides:
```text
lib: features function which publishes all internal features.
```
##### tunic-user-calendar
##### tunic-user-calling
##### tunic-user-contacts
##### tunic-user-email
##### tunic-user-maps
##### tunic-user-messaging
##### tunic-user-social-media
##### tunic-user-user
##### tunic-user-wallet

### tunic-third-party
Provides:
```text
lib: features function which publishes all internal features.
```
#### tunic-containers
#### tunic-git
#### tunic-i2p-router
#### tunic-jellyfin
#### tunic-signal
#### tunic-simplex
#### tunic-ssh
#### tunic-tor-node
#### tunic-vnc
#### tunic-vpn
#### tunic-xmpp

##
