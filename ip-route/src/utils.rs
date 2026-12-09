use netlink_bindings::{
    nftables::{self, ChainedFinal, InetHook as Hook, InetHookPrio as Prio, Nfgenmsg},
    rt_link::{self, RtextFilter},
    traits::{self, NetlinkRequest},
    utils::{self, Rec},
};
use netlink_socket2::{ReplyError, std::NetlinkSocket};
use std::{
    cell::{LazyCell, RefCell},
    collections::HashSet,
    io::ErrorKind,
    sync::LazyLock,
};

thread_local! {
    pub static THREAD_SOCKET: RefCell<LazyCell<NetlinkSocket>>
        = RefCell::new(LazyCell::new(NetlinkSocket::new));
}

pub fn get_ifindex_str(ifname: &str) -> u32 {
    get_ifindex(ifname.as_bytes())
}

pub fn get_ifindex(ifname: &[u8]) -> u32 {
    THREAD_SOCKET.with_borrow_mut(|sock| {
        let mut req = rt_link::Request::new().op_getlink_do(&Default::default());
        req.encode()
            .push_ext_mask(
                RtextFilter::Vf as u32
                    | RtextFilter::SkipStats as u32
                    | RtextFilter::NameOnly as u32,
            )
            .push_ifname_bytes(ifname);

        let mut res = 0;
        if let Ok(mut iter) = sock.request(&req)
            && let Ok((header, _attrs)) = iter.recv_one()
        {
            res = header.ifi_index as u32;
        }
        res
    })
}

pub fn iptables_get_latest_gen_id(sock: &mut NetlinkSocket) -> Result<u32, ReplyError> {
    let request = nftables::Request::new().op_getgen_do(&Nfgenmsg::new());
    let mut iter = sock.request(&request)?;
    let (_, attrs) = iter.recv_one()?;

    Ok(attrs.get_id()?)
}

pub trait IptablesDo {
    fn iptables_request<R: NetlinkRequest>(&mut self, req: &R) -> Result<(), ReplyError>;
}

impl IptablesDo for NetlinkSocket {
    fn iptables_request<R: NetlinkRequest>(&mut self, req: &R) -> Result<(), ReplyError> {
        iptables_request(self, req)
    }
}

/// Submit an nftables transaction using the current generation id (genid), retrying if necessary.
///
/// For simple changes (inserting a rule or deleting it by handle) this is what you need.
///
/// For more complex changes (moving rules across entire tables) this ensures changes stay
/// consistent while a program inspects the current nftables state and executes a request that
/// modifies it. In such cases you may want write this loop yourself, ensuring that both your
/// queries and subsequent changes are performed against the same genid, retrying if necessary.
pub fn iptables_request<R: NetlinkRequest + ?Sized>(
    sock: &mut NetlinkSocket,
    req: &R,
) -> Result<(), ReplyError> {
    if req.flags() & libc::NLM_F_DUMP as u16 == libc::NLM_F_DUMP as u16 {
        *WARN_DUMP_ONCE;
    }

    let mut batch_header = nftables::Nfgenmsg::new();
    batch_header.set_res_id(10);

    let mut default_tables = DefaultTables::default();
    let mut buf = Vec::new();

    loop {
        let gen_id = iptables_get_latest_gen_id(sock)?;

        let mut c = nftables::Chained::new_with_buf(&mut buf, sock.reserve_seq(256));

        c.request()
            .op_batch_begin_do(&batch_header)
            .encode()
            .push_genid(gen_id);

        c.with_request(req);

        c.request().op_batch_end_do(&batch_header);

        match sock.request_chained(&c.finalize())?.recv_all() {
            Ok(()) => return Ok(()),
            Err(err) if err.as_io_error().kind() == ErrorKind::Interrupted => continue,
            Err(err)
                if err.as_io_error().kind() == ErrorKind::NotFound
                    && default_tables.try_create_from_request(sock, req) =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn iptables_request_chained(
    sock: &mut NetlinkSocket,
    chained: &ChainedFinal,
) -> Result<(), ReplyError> {
    for (h, _) in utils::IterableMessages::new(chained.buf()) {
        if h.r#flags & libc::NLM_F_DUMP as u16 == libc::NLM_F_DUMP as u16 {
            *WARN_DUMP_ONCE;
        }
    }

    let mut batch_header = nftables::Nfgenmsg::new();
    batch_header.set_res_id(10);

    let mut default_tables = DefaultTables::default();
    let mut buf = Vec::new();
    loop {
        let gen_id = iptables_get_latest_gen_id(sock)?;

        let mut c = nftables::Chained::new_with_buf(&mut buf, sock.reserve_seq(256));

        c.request()
            .op_batch_begin_do(&batch_header)
            .encode()
            .push_genid(gen_id);

        c.with_chained(chained);

        c.request().op_batch_end_do(&batch_header);

        match sock.request_chained(&c.finalize())?.recv_all() {
            Ok(()) => return Ok(()),
            Err(err) if err.as_io_error().kind() == ErrorKind::Interrupted => continue,
            Err(err)
                if err.as_io_error().kind() == ErrorKind::NotFound
                    && default_tables.try_create_from_messages(sock, chained.buf()) =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

pub fn iptables_request_raw(sock: &mut NetlinkSocket, req: &[u8]) -> Result<(), ReplyError> {
    for (h, _) in utils::IterableMessages::new(req) {
        if h.r#flags & libc::NLM_F_DUMP as u16 == libc::NLM_F_DUMP as u16 {
            *WARN_DUMP_ONCE;
        }
    }

    let mut batch_header = nftables::Nfgenmsg::new();
    batch_header.set_res_id(10);

    let mut default_tables = DefaultTables::default();
    let mut buf = Vec::new();
    loop {
        let gen_id = iptables_get_latest_gen_id(sock)?;

        let mut c = nftables::Chained::new_with_buf(&mut buf, sock.reserve_seq(256));

        c.request()
            .op_batch_begin_do(&batch_header)
            .encode()
            .push_genid(gen_id);

        for (h, r) in utils::IterableMessages::new(req) {
            c.request()
                .set_flags(h.flags)
                .op_do(h.r#type, &Nfgenmsg::new_from_zeroed(&r))
                .encode()
                .as_vec_mut()
                .extend_from_slice(&r[Nfgenmsg::len()..]);
        }

        c.request().op_batch_end_do(&batch_header);

        match sock.request_chained(&c.finalize())?.recv_all() {
            Ok(()) => return Ok(()),
            Err(err) if err.as_io_error().kind() == ErrorKind::Interrupted => continue,
            Err(err)
                if err.as_io_error().kind() == ErrorKind::NotFound
                    && default_tables.try_create_from_messages(sock, req) =>
            {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

static WARN_DUMP_ONCE: LazyLock<()> = LazyLock::new(|| {
    eprintln!("ip-route: You're using iptables_request() to send nftables DUMP request.");
    eprintln!("ip-route: This's probably an error. Use NetlinkSocket::request() instead.");
});

#[derive(Default)]
struct DefaultTables {
    tried: bool,
}

impl DefaultTables {
    fn try_create_from_request<R: NetlinkRequest + ?Sized>(
        &mut self,
        sock: &mut NetlinkSocket,
        request: &R,
    ) -> bool {
        if self.tried {
            return false;
        }
        self.tried = true;

        let tables = TableChains::new_from_request(request);

        if tables.tables.is_empty() && tables.chains.is_empty() {
            return false;
        }

        try_create_default_tables(sock, &tables).is_ok()
    }

    fn try_create_from_messages(&mut self, sock: &mut NetlinkSocket, buf: &[u8]) -> bool {
        if self.tried {
            return false;
        }
        self.tried = true;

        let tables = TableChains::new_from_messages(buf);

        if tables.tables.is_empty() && tables.chains.is_empty() {
            return false;
        }

        try_create_default_tables(sock, &tables).is_ok()
    }
}

fn try_create_default_tables(
    sock: &mut NetlinkSocket,
    tables: &TableChains,
) -> Result<(), ReplyError> {
    let mut batch_header = nftables::Nfgenmsg::new();
    batch_header.set_res_id(10);

    let mut buf = Vec::new();
    loop {
        let gen_id = iptables_get_latest_gen_id(sock)?;

        let mut c = nftables::Chained::new_with_buf(&mut buf, sock.reserve_seq(256));

        c.request()
            .op_batch_begin_do(&batch_header)
            .encode()
            .push_genid(gen_id);

        for (fam, table) in &tables.tables {
            c.request()
                .set_create()
                .op_newtable_do(&nftables::Nfgenmsg {
                    nfgen_family: *fam,
                    ..Default::default()
                })
                .encode()
                .push_name_bytes(table);
        }

        for (fam, table, chain) in &tables.chains {
            let Some((ty, hook, prio)) = chain_to_hook(table, chain) else {
                continue;
            };

            c.request()
                .set_create()
                .op_newchain_do(&nftables::Nfgenmsg {
                    nfgen_family: *fam,
                    ..Default::default()
                })
                .encode()
                .push_table_bytes(table)
                .push_name_bytes(chain)
                .nested_hook()
                .push_num(hook as u32)
                .push_priority(prio as i32)
                .end_nested()
                .push_policy(nftables::Policy::Accept as u32)
                .push_type_bytes(ty)
                .nested_counters()
                .push_packets(0)
                .push_bytes(0)
                .end_nested();
        }

        c.request().op_batch_end_do(&batch_header);

        match sock.request_chained(&c.finalize())?.recv_all() {
            Ok(()) => return Ok(()),
            Err(err) if err.as_io_error().kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[derive(Default)]
struct TableChains<'a> {
    tables: HashSet<(u8, &'a [u8])>,
    chains: HashSet<(u8, &'a [u8], &'a [u8])>,
}

impl<'a> TableChains<'a> {
    fn new_from_messages(body: &'a [u8]) -> Self {
        let mut res = Self::default();
        for (h, body) in utils::IterableMessages::new(body) {
            res.extract_from_request(h.r#type, h.flags, body);
        }
        res
    }

    fn new_from_request<R: NetlinkRequest + ?Sized>(request: &'a R) -> Self {
        let mut res = Self::default();
        let traits::Protocol::Raw { request_type, .. } = request.protocol() else {
            unreachable!()
        };
        res.extract_from_request(request_type, request.flags(), request.payload());
        res
    }

    fn extract_from_request(&mut self, ty: u16, flags: u16, body: &'a [u8]) {
        if flags & libc::NLM_F_DUMP as u16 == libc::NLM_F_DUMP as u16 {
            return;
        }

        if !is_op_creates_table(ty) {
            return;
        }

        if body.len() < Nfgenmsg::len() {
            return;
        }
        let (nfgen, body) = body.split_at(Nfgenmsg::len());
        let fam = Nfgenmsg::from_slice(nfgen).nfgen_family;

        // Table
        let mut table = None;
        for (attr, data) in utils::IterableChunks::new(body) {
            if attr.r#type == 1 {
                table = Some(until_null(data));
                self.tables.insert((fam, until_null(data)));
            }
        }

        // Chain
        if ty == 0x0a06 /* newrule */
            && let Some(table) = table
        {
            for (attr, data) in utils::IterableChunks::new(body) {
                if attr.r#type == 2 {
                    self.chains.insert((fam, table, until_null(data)));
                }
            }
        }
    }
}

fn until_null(data: &[u8]) -> &[u8] {
    data.split(|b| *b == 0).next().unwrap_or(data)
}

fn is_op_creates_table(ty: u16) -> bool {
    matches!(
        ty,
        0x0a03 /* newchain */
            | 0x0a06 /* newrule */
            | 0x0a09 /* newset */
            | 0x0a0c /* newsetelem */
            | 0x0a12 /* newobj */
            | 0x0a16 /* newflowtable */
    )
}

fn chain_to_hook(table: &[u8], chain: &[u8]) -> Option<(&'static [u8], Hook, Prio)> {
    let hook = match chain {
        b"PREROUTING" => Hook::PreRouting,
        b"INPUT" => Hook::LocalIn,
        b"FORWARD" => Hook::Forward,
        b"OUTPUT" => Hook::LocalOut,
        b"POSTROUTING" => Hook::PostRouting,
        _ => return None,
    };

    let (ty, prio): (&[u8], Prio) = match (table, chain) {
        (b"raw", _) => (b"filter", Prio::Raw),
        (b"mangle", _) => (b"filter", Prio::Mangle),
        (b"nat", b"PREROUTING" | b"OUTPUT") => (b"nat", Prio::NatDst),
        (b"nat", b"POSTROUTING" | b"INPUT") => (b"nat", Prio::NatSrc),
        (b"filter", _) => (b"filter", Prio::Filter),
        (b"security", _) => (b"filter", Prio::Security),
        _ => return None,
    };

    Some((ty, hook, prio))
}
