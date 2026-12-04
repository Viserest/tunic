
# TODO

```
Tunic                   Monorepo Root
  Apps                  Compilable binaries. * This line "Apps" just means "<root>/apps/" crates.
    Node                Compile for tunic daemon on Linux, Windows, MacOS. This includes functionality/implementation from Crates/Core, and Crates/Third-Party.
    Client              Compile for UI on Linux, Windows, MacOS, iOS, Android, HTML Web, CRE Web. This includes UI from Crates/*.
  Crates                .
    Core                Core tunic library
      Tunic             External Rust projects use this crate.
                          Path: ./crates/tunic
      Utils             .
                          Path: ./crates/core/utils
      Element           UI Elements are built as this then rendered for any type.
                          Path: ./crates/core/element
                          Types: Linux, Windows, MacOS, iOS, Android, HTML Web, CRE Web.
      Router            UI Routers are built as this then sent/rendered for any protocol/device.
                          Path: ./crates/core/router
                          Code Interface:
                          - Feature
                          - Implementation:
                            - Open port for all enabled protocols.
                            - Handle requests (may send request to other node).
                            - Send responses.
                          - UI Dashboard for Apps, Apps' Routers, Apps' Routers' Routes. View analytics, Update configuration.
                          Distributed:
                          - Nodes may not have all routes enabled, so Crate/Core/Node allows a request 
                            to still be handled but tunneled to a node which can handle it.
      Database          Storage of tables, lists, or files.
                          Path: ./crates/core/database
                          Code Interface:
                          - Feature
                          - Implementation:
                            - Handle requests (may send request to other node).
                            - Send responses.
                            - Router for lcrud on tables.
                          - UI Dashboard for Apps, Apps' Tables/Lists/Files. View analytics, Update configuration.
                          Distributed:
                          - Storage Schemas:
                            - In memory as binary.
                            - Filesystem as binary.
                            - Filesystem backup as json.
                          - Distributed Schemas:
                            - Local:    Currently this scope/table is only stored on this node.
                            - Mirror:   Currently this scope/table is mirrored to a group of nodes.
                            - Shard:    Currently this scope/table is split between a group of nodes, each storing a different section.
                          - Lookup Schemas:
                            - Cached:   Currently this scope/table/key are cached so lookup ends. 
                                          Cache doesnt have it:
                            - Local:    Currently this scope/table/key are in the database this node is running so lookup ends. 
                                          No internal database or it doesnt have it:
                            - Remote:   Currently this scope/table is at a certain node/group of nodes, so request it from there using Crate/Core/Node.
                                          Not found remotely so lookup ends.
      Node              Peer to peer communications. (Previously crates/p2p and now uses https://github.com/Viserest/libnoders)
                          Path: ./crates/core/node
                          Idea: All traffic sent between daemons will always go through this. LibNodeRs will provide the connection, this crate will create the identity  and payload type. One payload will be used for this entire project, so use a very large enum.
                          Code Interface:
                          - Feature
                          - Implementation
                            - Open port for send/receive traffic.
                            - Handle requests for traffic from other nodes.
                            - Send responses to traffic from other nodes.
                          - UI Dashboard
                          Distributed:
                          - All nodes know what eachother can do. If a router is split in two, one node knows the other contains the rest of the routes.
                          - All traffic is request/response.
                          - Packets: version(u8), type(Ex. Database Request), payload([scope/table: "", key: ""]).
    Premade             Premade applications
      Office-Suite      Office products which are also used personally or for education.
        User            User accounts.
                          Path: ./crates/premade/user
                          Code Interface:
                          - Feature
                          - Implementation
                            - Open port for LDAP.
                            - Modify user information. Password hashing.
                            - Other tables can have records owned by users. Handle that.
                            - Router for lcrud on user and session tables.
                          - UI Dashboard for Apps' Users, Apps' Users' Information. View/update user information.
        Contacts        User's contacts.
                          Path: ./crates/premade/user
                          Idea: Keep track of user's contact's information.
                          Information:
                          - Name:     First, Middle, Last
                          - Company:  Name, Address, Role
                          - Phone:    Type(Mobile, Landline, Work, ...), Phone Number
                          - Email:    Type(Personal, Work, School, ...), Email Address
                          - Address:  Address
                          - Website:  Type(Personal, Work, School, ...), Website
                          - Notes:    Random stuff
                          Code Interface:
                          - Feature
                          - Implementation
                            - Router for lcrud on contacts table.
                          - UI Dashboard for Apps' Users' Contacts. View/update user's contact information. Direct link from Crates/Premade/User.
        A/V Calls       Audio and Video calls. Also screensharing.
                          Path: ./crates/premade/user
                          Idea: Does an initialize request for what protocol to call over. Allows either direct peer-to-peer or across a client-server-client.
                          Code Interface:
                          - Feature
                          - Implementation
                            - Uses Crate/Premade/Contacts to easily initialize a call.
                            - Protocols implemented would allow peer-to-peer or client-server-client.
                            - Implements screensharing.
                            - Implements group calls.
                          - UI Dashboard for Apps' Users' Calling. Direct link from Crates/Premade/Contacts.
        Messages        Remake of Microsoft Teams, Google Chat.
                          Path: ./crates/premade/user
                          Idea: Does an initialize request for what protocol to send over. Allows either direct peer-to-peer or across a client-server-client. Includes presence status.
                          Code Interface:
                          - Feature
                          - Implementation
                            - Uses Crate/Premade/Contacts to easily send a message.
                            - Protocols implemented would allow peer-to-peer or client-server-client.
                            - Implements group messages.
                            - All message formats (any platform, any protocol) must be converted into 1 implemenation in rust structs and database tables.
                            - Router for lcrud on message tables.
                          - UI Dashboard for Apps' Users' Messaging. Direct link from Crates/Premade/Contacts.
        Email           Remake of Microsoft Outlook, Google Gmail.
                          Path: ./crates/premade/user
                          Idea: Better email threads. Different internal structure but can send over old SMTP and IMAP/POP3.
                          Current Email Concepts:
                            Email Contacts:
                            - From:           Message FROM this email address.
                            - Sender:         Message FROM email address SENT AS this email address.
                            - Reply-To:       Message reply SENT TO this email address.
                            - To:             Message directed TO this email address.
                            - Cc:             Message also sent TO this email address.
                            - Bcc:            Message also blindly sent TO this email address.
                            Threads:
                            - Message Id:     Message's Id.
                            - References:     List of previous message ids.
                            - In-Reply-To:    Replying to last message id.
                            Message:
                            - Text:           Text content.
                            - Html:           Html content.
                            - Forwards:       Message chain pulled in.
                            - Attachments:    Files.
                          Code Interface:
                          - Feature
                          - Implementation
                            - Open ports for STMP, IMAP, POP3 traffic.
                            - All email formats (any platform, any protocol) must be converted into 1 implemenation in rust structs and database tables.
                            - Router for lcrud on email tables.
                          - UI Dashboard for Apps' Users' Emails. View/Update user's emails. Direct link from Crates/Premade/User.
        Wallet          Remake of Google Wallet, Venmo, Cashapp, Paypal.
                          Path: ./crates/premade/user
                          Idea: Digital wallets for transfering money from wallet to wallet. Used in Crates/Premade/Business/Store.
                          Code Interface:
                          - Feature
                          - Implementation:
                            - Secure wallets. Possible refunds.
                            - Router for lcrud on financial tables.
                          - UI Dashboard for Apps' Users' Wallets. View/Update user's wallet information. Direct link from Crates/Premade/User.
        Calendar        Remake of Apple Calendar, Google Calendar.
                          Path: ./crates/premade/user
                          Code Interface:
                          - Feature
                          - Implementation
                            - Add events and include place and time.
                            - Schedule reminders.
                            - Router for lcrud on email tables.
                          - UI Dashboard for Apps' Users' Calendar/Events. Direct link from Crates/Premade/User.
        Drive           Remake of Microsoft OneDrive, Google Drive, Syncthing.
                          Path: ./crates/premade/storage
                          Idea: Online storage but also synchronizing to local computer. File converter.
                          Storage On Filesystem: "<data-dir>/<id>"
                          Storage Tree: 
                          - Directories
                          - Files
                          - Revisions
                          Code Interface:
                          - Feature
                          - Implementation
                            - Storage on filesystem at "<data-dir>/<id>". 
                            - Traffic to move file from one node to other node using node tunnel.
                            - Traffic using any protocol, http, ftp, amazon s3's way, google drive's way, cloudflare r2's way, etc.
                            - Router for lcrud from directory/file/revision tables.
                          - UI Dashboard for Apps' Users' Directories/Files. Direct link from Crates/Premade/User.
        Documents       Remake of Microsoft Word, Google Docs, LibreOffice Writer, Artcraft Wordcraft.
                          Path: ./crates/premade/storage
                          Idea: Rich text document UI. Save to filesystem or Crates/Premade/Drive.
                          Also: I dont really want this to be remade. If any of the mentioned programs can be inserted here that would be best. Artcraft uses Rust and EGUI but it would need an integration to save to Crates/Premade/Drive.
                          Code Interface:
                          - Feature
                          - UI Dashboard from a mentioned program -- if possible.
        Spreadsheet     Remake of Microsoft Excel, Google Sheets, LibreOffice Calc.
                          *Docs of Crates/Premade/Documents
        Presentation    Remake of Microsoft PowerPoint, Google Slides, LibreOffice Presentor.
                          *Docs of Crates/Premade/Documents
        Illistrator     Remake of Microsoft Drawing, Google Drawing, LibreOffice Illistrator.
                          *Docs of Crates/Premade/Documents
        Social-Media    Remake of any social media platform.
                          Path: ./crates/premade/user
                          Idea: Basically a way to publish files inside of Drive.
                          Platforms:
                          - Twitter/Mastodon/Matrix/Bluesky:  text block content.          Markdown files (Text, links).
                          - Craigslist/Facebook Marketplace:  marketplaces.                Markdown files (Description, image links).
                          - Vine/Instagram:                   short video/images content.  Video files/Image directory.
                          - Youtube(Publishing):              video content.               Video files.
                          For your page algorithm:
                          - Create the matrix on published post. Take hashtags, text, etc to determine. 
                          - Each post has a matrix of topics, genres, ideas, believes then all subtopics, subgenres, etc.
                          - Each post has a duration of viewtime. User would have an average viewtime. Duration above average, increases all numbers in the post's matrix. Duration below average, decreases all numbers in the post's matrix. (Matrix multiplation by scalar.) If it is an outlier above/below then skip.
                          - User algorithm fyp matrix. Simple calculation idea: User matrix = User matrix + Post matrix * Duration scalar.
                          - User provided fyp matrix. The level of sway toward the algorithm fyp matrix. Simple calculation idea: User used matrix = User algorithm matrix * User provided matrix * Sway level. (Sway level means: 100%, then override algorithm matrix; 0%, then ignore provided matrix.)
                          Code Interface:
                          - Feature
                          - Implementation
                            - Quick-post ui: Create text as markdown, Save to Crates/Premade/Drive, Then post in one UI flow.
                            - For you page algorithms.
                          - UI Dashboard for Apps' users' posts (viewing your feed, searching, publishing).
        Media           Remake of Youtube(Viewing), Jellyfin.
                          Path: ./crates/premade/storage
                          Idea: A library is a Crates/Premade/Drive directory
                          Library Kind:
                          - Movie (Form: "/<name>")
                          - Music (Form: "/<artist>/<album>/<song>")
                          - Show (Form: "/<name>/<season>/<episode>")
                          - Podcast/Live Stream (Form: "/<channel>/<name>/<season?>/<episode>")
                          - Medium Form (Normal YT Video) (Form: "/<channel>/<name>")
                          - Short Form (Instagram Reels, Youtube Shorts, Tiktok) (Form: "/<channel>/<name>")
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
        Maps            Remake of Google Maps, Waze, OpenStreetMap, ATAK.
                          Path: ./crates/premade/user
                          Idea: Combine ATAK and Waze ideas using OpenStreetMap data.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
      Health            .
        Daily Habits    .
                          Path: ./crates/premade/health
        Food            Remake of Stupid Simple Macro Tracker, MyFitnessPal.
                          Path: ./crates/premade/health
                          Idea: 
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
        Workout         Remake of Strava, Lyfta, Strong Workout Tracker Gym Log, OpenGym.
                          Path: ./crates/premade/health
                          Idea: 
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
      Education         .
        HPC             High performance computing. 
                          Path: ./crates/premade/education
                          Idea: 
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
        Games           Games to play.
                          Path: ./crates/premade/health
                          Idea: Normal games built within this, Something to please the mind.
                          Games:
                          - Chess
                          - Checkers
                          - Sudoku
                          - Wordle, Many different rulesets:
                            - Original: Typed letter is grey(not in the word), yellow(in the word), green(in this position).
                            - Harder: Count of each grey, yellow, green but not on the letter.
                          - Solitaire
                          - Hexagon tiles, Whoever gets the most tiles, Played like Risk.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
        Intelligence    Natural language processor, Calculator, Game AI
                          Path: ./crates/premade/health
                          Idea: 
                          Natural language processor:
                          - English only.
                          - Take a sentence and compute what the sentence means using lexer/parser/understander.
                          - If the sentence sounds like a command, then ask if the understood command is correct, then run. A command in this context means to update a configuration, but allow this to be expanded. This is separate from tunic-node commands or arguments.
                          Calculator Ideas: Parse an expression, Math forms, Premade formulas, Units/Dimensions, Quantity(Number + Unit)
                          Calculator Types:
                          - Geometry
                          - Algebra
                          - Trigonometry
                          - Calculus (Limits, Differentation, Integral)
                          - Series
                          Game AI: Played on Crates/Core/Education/Games but the intelligence lives here.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
      Business          .
        Hiring          Online or in-person applications. Manage applicants.
                          Path: ./crates/premade/business
                          Idea: Online application webpage, In-Person paper application inputted into this, Applicant to Hired flow.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
        Store           Online or cash register store. Manage products, product categories, inventory.
                          Path: ./crates/premade/business
                          Idea: Online store webpage, Cash register webpage, Analytics dashboard.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
    Third-Party         Recreations of external daemon processes
                          Idea: Using any protocol and also possibly through the node tunnel, these protocols are able to run. Running these daemons in this container daemon allows a ui dashboard for viewing/updating config, or viewing analytics.
      Proxmox/Docker    Basically a remake of Proxmox. Server-virtualization platform.
                          Path: ./crates/third-party/containers
                          Proxmox features described by ChatGPT:
                          """
                          Main features include:
                          - Virtual machines and containers: Run full virtual machines with KVM, or lightweight Linux containers with LXC.
                          - Web-based management: Manage hosts, guests, storage, and networks from one interface; command-line tools and an API are also available.
                          - Clustering and high availability: Group multiple hosts, migrate running VMs between them, and configure services to restart on another node if a host fails.
                          - Flexible storage: Use local storage such as ZFS or LVM, shared storage such as NFS and iSCSI, or distributed storage such as Ceph.
                          - Networking: Configure bridges, VLANs, and software-defined networks, including options for isolated or multi-tenant networks.
                          - Backups and recovery: Schedule VM and container backups, and integrate Proxmox Backup Server for incremental backups, encryption, and file-level restores.
                          - Access controls and firewall: Manage users and permissions, and apply firewall rules to hosts, virtual machines, and containers.
                          """
                          Idea: To use a virtualization platform, docker must be installed. This would only provide a UI dashboard. This would be used if this project doesn't implement something the user wants. 
                          Core Interface:
                          - Feature
                          - Implementation
                            - VMs and containers: This is NOT implemented in this project. It uses docker but traffic moves over Crates/Core/Node tunnels.
                            - Communication:
                              - Tunic-Daemon -> Docker: Uses unix sockets (Default: /var/run/docker.sock)
                              - NodeA -> NodeB -> Docker: Uses the node tunnel then the unix socket. Node tunnel sends the same commands that docker uses, just wrapped by the node packet.
                            - Management: 
                              - Manage hosts(nodes), 
                              - Storage(local or remote through Crates/Premade/Drive), 
                              - Automated backups(through storage), 
                              - Subnets(not using IPs, but using Node ids)
                            - Clustering: Nodes and node tunnels are already the clustering but have the ability to migrate VMs and images between them.
                            - Access controls:
                              - Manage users and permissions.
                              - Firewall rules.
                          - UI Dashboard for App's Docker management. Everything is configurable.
                          Code Interface:
                          - Feature
                          - Implementation
                          - UI Dashboard
      VNC/noVNC         View a linux desktop using VNC or noVNC through browser. Abstraction on top of VNC and noVNC.
                          Path: ./crates/third-party/vnc
                          Environment:
                          - If the node has a desktop package, you can connect to the node's desktop.
                          - If the node has a desktop package, startup a docker container which has a desktop package.
                          - If the node doesnt have docker then it isnt possible on this node.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      SSH               Run commands on a remote computer. Abstraction on top of OpenSSH.
                          Path: ./crates/third-party/ssh
                          Environment:
                          - If the node has ssh, you can connect to the node's ssh.
                          - If the node doesnt have ssh, startup a docker container which you can ssh into.
                          - If the node doesnt have docker then it isnt possible on this node.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      VPN               Abstraction on top of Wireguard.
                          Path: ./crates/third-party/vpn
                          Idea: Wireguard is part of the linux kernel so continue using that. 
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
                          Config:
                          - Interface
                            - Interface name, such as wg0
                            - VPN address(es) and subnet(s), such as 10.8.0.1/24—configured on the Linux interface
                            - UDP listen port
                            - Server private key—normally generated once and kept out of ordinary dashboard views
                            - Optional firewall mark (FwMark)
                          - Each peer/client
                            - Display name or description—your app’s metadata; WireGuard doesn’t use it
                            - Public key
                            - Optional preshared key
                            - VPN IP address or routed prefixes (AllowedIPs)
                            - Endpoint address and port, when appropriate
                            - Persistent keepalive interval
                            - Enabled/disabled status; disabling could remove the peer from the live configuration while retaining its record
                          - Separate network settings, if the server routes traffic
                            - IP forwarding on/off
                            - Firewall rules governing which peers or networks can communicate
                            - NAT/masquerading rules, if clients need access to the internet through the server
                            - Routes to networks reachable through the VPN
                          - Useful read-only status
                            - Latest handshake time
                            - Bytes sent and received
                            - Current endpoint
      Git-Server        Abstraction on top of Git.
                          Path: ./crates/third-party/git
                          Idea: Git already handles everything perfectly (maybe except large files or binary files).
                          Code Interface: 
                          - Feature
                          - UI Dashboard to view status and manage config.
                          Config: 
                          - Server
                            - Server name and public hostname
                            - Git access methods enabled: SSH, HTTPS, or both
                            - SSH and HTTPS ports
                            - Repository storage directory
                            - Default repository visibility for new repos
                            - Maximum repository size or push size
                            - Backup schedule and retention
                            - Allowed Git protocol features or server-side policies
                          - Each repository
                            - Name, description, and owner or organization
                            - Visibility: private, internal, or public
                            - Default branch
                            - Users or teams with read, write, or admin access
                            - Branch protection rules, such as requiring reviews or blocking force-pushes
                            - Push restrictions, such as allowed file sizes or required commit-signing policies
                            - Repository hooks or automation settings
                            - Archive or deletion status
                          - Users and authentication
                            - User accounts and team memberships
                            - SSH public keys
                            - HTTPS access method, such as tokens or an external identity provider
                            - Account status: active, suspended, or pending
                            - Role or permission assignments
                          - Status the dashboard could show
                            - Git service health and version
                            - Repository count and storage used
                            - Per-repository size, last activity, and default branch
                            - User and team counts
                            - Recent clone, fetch, and push activity
                            - Backup status and last successful backup
      P2P               .
        Tor-Node        Runs the tor node with a dashboard for config.
                          Path: ./crates/third-party/tor-node
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
        I2P-Router      Runs the i2p router with a dashboard for config.
                          Path: ./crates/third-party/i2p-router
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      Jellyfin          Abstraction on top of Crates/Premade/Media.
                          Path: ./crates/third-party/jellyfin
                          Idea: Crates/Premade/Media already provides a ui, so this will provide a compatible jellyfin protocol implementation.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      XMPP              Abstraction on top of Crates/Premade/Message.
                          Path: ./crates/third-party/xmpp
                          Idea: Crates/Premade/Message already provides a ui, so this will provide a compatible XMPP protocol implementation.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      Signal            Abstraction on top of Crates/Premade/Message.
                          Path: ./crates/third-party/signal
                          Idea: Crates/Premade/Message already provides a ui, so this will provide a compatible Signal protocol implementation.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.
      Simplex           Abstraction on top of Crates/Premade/Message.
                          Path: ./crates/third-party/simplex
                          Idea: Crates/Premade/Message already provides a ui, so this will provide a compatible Simplex protocol implementation.
                          Code Interface:
                          - Feature
                          - UI Dashboard to view status and manage config.

[1] "CRE Web": My web browser project hosted at https://github.com/Viserest/brewster.git
[2] "LibNodeRs": My peer-to-peer library hosted at https://github.com/Viserest/libnoders.git
```

## Reiteration of the project tree

```text
1. All crates publish an UI.
2. All crates publish an API.
3. The highest level of each branch in the tree is a crate.

crates/
  tunic/
  proc-macros/
  core/
    utils/
    element/
    router/
    database/
    node/
  premade/
    user/
      user/
      contacts/
      calling/
      messaging/
      email/
      calendar/
      social-media/
      wallet/
      maps/
    storage/
      drive/
      docs/
      media/
    health/
      habits/
      food/
      workout/
    education/
      hpc/
      games/
      intelligence/
    business/
      hiring/
      store/
  third-party/
    containers/
    vnc/
    ssh/
    vpn/
    git/
    tor-node/
    i2p-router/
    jellyfin/
    xmpp/
    signal/
    simplex/
```

## Code Interface

All code interfaces have feature and UI dashboard and some have implementations. 
`FeatureTrait` will be interface for every single feature.
If every single feature publishes the same function, it will be in this trait.

Example:
All code interfaces publish a router of pages of elements.

## Multiple tunic apps running

If you look inside of the code for the header "Library API Schema" it shows
multiple tunic apps being created and nested at different scopes. This works by
running ONE tunic app, then uses scopes to determine if the inner-apps should load,
whos tables to view, etc.

## Deployments

### Concept

```
Node 1
  Rust compiler
  Deploy.sh
    Reads Tunic-Daemon nodelist(node id, ip address, port)
    Ssh:
      Sends compiled binary to each node
      Runs new binary
        Tries to listen on receive ports but old binary is still listening (repeated errors)
        Node send port is random so it will connect to the nodelist
      Waits for activation on nodelist
      Kills old binary
  Tunic-Daemon
    Ssh
Node 2
  Tunic-Daemon
    Ssh
Node 3
  Tunic-Daemon
    Ssh
Node 4
  Tunic-Daemon
    Ssh
Node 5
  Tunic-Daemon
    Ssh
```

### Script

Each SSH session starts without waiting for the previous one to finish.
The script then waits for all sessions and exits nonzero if any deployment fails. 
Their output may interleave; prefix output with the hostname or log each session separately if that’s a problem.

```bash
hosts=(server1.local server2.local server3.local)
pids=()

for host in "${hosts[@]}"; do
    echo "Deploying to $host."
    ssh "$host" 'bash -se' <<'REMOTE' &
cd /srv/app
git pull --ff-only
npm ci
npm run build
sudo systemctl restart app
REMOTE
    pids+=("$!")
done

status=0
for pid in "${pids[@]}"; do
    wait "$pid" || status=1
done

echo "Done."
exit "$status"
```

## Library API Schema

### Structure/Enum Method
This one is nice when you have a list of config to handle and you want to see all the options. Like for the Features struct.

Maybe make this a non-standard API but still possible this way.

```rust
fn main() {
    App::new("")
        .nest(App::new("csigns")
            .nest(App::tunic("tunic", Features { // Tunic app at $/csigns/tunic
                user: Opt::User { scope: "user" },
                storage: Opt::Storage { scope: "storage" },
                store: Opt::Store { scope: "store" },
                ..Default::default(),
            }))
            .router(Router::new("index", vec![ // Router at $/csigns/index
                Route::Get     { scope: "public",     path: "/",          callback: || {} }
                Route::Get     { scope: "public",     path: "/about",     callback: || {} }
                Route::Get     { scope: "public",     path: "/contact",   callback: || {} }
                Route::Instead { scope: "store/page", path: "/store",     other: "$/csigns/tunic/store/page" } // Just make this path connect with other
                Route::Instead { scope: "store/apis", path: "/api/store", other: "$/csigns/tunic/store/apis" } // Just make this path connect with other
                Route::Get     { scope: "admin",      path: "/admin",     callback: || {} }
            ]))
        )
        .nest(App::tunic("tunic", Features { // Tunic app at $/tunic
            user: Opt::User { scope: "user" },
            storage: Opt::Storage { scope: "storage" },
            documents: Opt::Documents { scope: "documents" },
            presentation: Opt::Presentation { scope: "presentation" },
            spreadsheet: Opt::Spreadsheet { scope: "spreadsheet" },
            illistrator: Opt::Illistrator { scope: "illistrator" },
            ..Default::default(),
        }))
        .start();
}
```

### Function Method
This one is very condensed comparitively. But when your enabling features through function calls, it removes the visual list of options. 

This one should be the standard API.

```rust
fn main() {
    App::new("")
        .nest(App::new("csigns")
            .nest(App::tunic("tunic") // Tunic app at $/csigns/tunic
                .user()
                .storage()
                .store()
            )
            .router(Router::new("index") // Router at $/csigns/index
                .get("public", "/", || {})
                .get("public", "/about", || {})
                .get("public", "/contact", || {})
                .instead("store/page", "/store", "$/csigns/tunic/store/page") // Just make this path connect with other
                .instead("store/apis", "/api/store", "$/csigns/tunic/store/apis") // Just make this path connect with other
                .get("admin", "/admin", || {})
            )
        )
        .nest(App::tunic("tunic") // Tunic app at $/tunic
            .user()
            .storage()
            .documents()
            .presentation()
            .spreadsheet()
            .illistrator()
        )
        .start();
}
```
