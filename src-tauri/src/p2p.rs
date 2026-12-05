use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::str::FromStr;
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use chrono::Local;
use futures_util::StreamExt;
use iroh::endpoint::{presets, Connection, PortmapperConfig};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::models::{
    P2pState, PairingTicketInfo, PersonalSyncSnapshot, SyncPeerResult, SyncProjectIdentity,
    TeamInboxItem, TeamSyncNote, TrustedPeer, TrustedPeerView,
};
use crate::store::{decode_hex_32, encode_hex, SevoStore};

pub const ALPN_PAIR: &[u8] = b"sevo/pair/1";
pub const ALPN_PERSONAL: &[u8] = b"sevo/personal/1";
pub const ALPN_TEAM: &[u8] = b"sevo/team/1";
pub const MDNS_SERVICE_NAME: &str = "sevo";

const PAIRING_TICKET_PREFIX: &str = "sevo-peer://";
const PAIRING_TICKET_VERSION: u8 = 2;
const PAIRING_TOKEN_TTL_SECS: u64 = 15 * 60;
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(45);
const CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
struct PendingPairingToken {
    role: String,
    projects: Vec<String>,
    space_mode: String,
    invitee_role: String,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct PairingTicketPayload {
    endpoint_id: String,
    token: String,
    ip_addrs: Vec<String>,
    relay_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairRequest {
    token: String,
    device_name: String,
    #[serde(default)]
    ip_addrs: Vec<String>,
    #[serde(default)]
    relay_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairResponse {
    accepted: bool,
    error: Option<String>,
    server_device_name: String,
    assigned_role: String,
    #[serde(default)]
    assigned_projects: Vec<String>,
    #[serde(default)]
    space_mode: String,
    #[serde(default)]
    invitee_role: String,
    #[serde(default)]
    server_ip_addrs: Vec<String>,
    #[serde(default)]
    server_relay_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonalSyncRequest {
    snapshot: PersonalSyncSnapshot,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonalSyncResponse {
    snapshot: PersonalSyncSnapshot,
    peer_added_notes: usize,
    peer_updated_notes: usize,
    peer_conflict_proposals: usize,
    peer_added_habits: usize,
    #[serde(default)]
    peer_deleted_notes: usize,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamSyncRequest {
    device_name: String,
    #[serde(default)]
    shared_projects: Vec<String>,
    #[serde(default)]
    maintainer_projects: Vec<String>,
    #[serde(default)]
    peer_mode_projects: Vec<String>,
    team_notes: Vec<TeamSyncNote>,
    queued_inbox: Vec<TeamInboxItem>,
    #[serde(default)]
    project_identities: Vec<SyncProjectIdentity>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamSyncResponse {
    device_name: String,
    #[serde(default)]
    shared_projects: Vec<String>,
    #[serde(default)]
    maintainer_projects: Vec<String>,
    #[serde(default)]
    peer_mode_projects: Vec<String>,
    team_notes: Vec<TeamSyncNote>,
    accepted_inbox_ids: Vec<String>,
    remote_queued_inbox: Vec<TeamInboxItem>,
    #[serde(default)]
    project_identities: Vec<SyncProjectIdentity>,
}

struct ActiveRuntime {
    endpoint: Endpoint,
    lan_only: bool,
    accept_task: JoinHandle<()>,
    mdns_task: Option<JoinHandle<()>>,
}

pub struct P2pManager {
    store: Arc<StdMutex<SevoStore>>,
    runtime: AsyncMutex<Option<ActiveRuntime>>,
    pending_tokens: Arc<StdMutex<HashMap<String, PendingPairingToken>>>,
    lan_peers: Arc<StdRwLock<HashMap<EndpointId, Vec<SocketAddr>>>>,
}

impl P2pManager {
    pub fn new(store: Arc<StdMutex<SevoStore>>) -> Self {
        Self {
            store,
            runtime: AsyncMutex::new(None),
            pending_tokens: Arc::new(StdMutex::new(HashMap::new())),
            lan_peers: Arc::new(StdRwLock::new(HashMap::new())),
        }
    }

    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, SevoStore>, String> {
        self.store
            .lock()
            .map_err(|_| "内部存储锁异常，请重试".to_string())
    }

    fn load_secret_key(&self) -> Result<(SecretKey, String, bool, bool), String> {
        let cfg = self.lock_store()?.get_p2p_config()?;
        let bytes = decode_hex_32(&cfg.secret_key_hex)?;
        let secret = SecretKey::from_bytes(&bytes);
        Ok((secret, cfg.device_name, cfg.enabled, cfg.lan_only))
    }

    pub async fn start_if_enabled(&self) -> Result<(), String> {
        let (secret, _, enabled, lan_only) = self.load_secret_key()?;
        if !enabled {
            self.stop_runtime().await;
            return Ok(());
        }
        self.bind_runtime(secret, lan_only, false).await
    }

    #[cfg(test)]
    pub(crate) async fn start_loopback_for_test(&self) -> Result<(), String> {
        let (secret, _, _, _) = self.load_secret_key()?;
        self.bind_runtime(secret, true, true).await
    }

    pub async fn stop_runtime(&self) {
        let active = {
            let mut guard = self.runtime.lock().await;
            guard.take()
        };
        if let Some(rt) = active {
            rt.accept_task.abort();
            if let Some(mdns_task) = rt.mdns_task {
                mdns_task.abort();
            }
            rt.endpoint.close().await;
        }
        if let Ok(mut lan) = self.lan_peers.write() {
            lan.clear();
        }
    }

    async fn bind_runtime(
        &self,
        secret_key: SecretKey,
        lan_only: bool,
        loopback_test: bool,
    ) -> Result<(), String> {
        self.stop_runtime().await;

        let alpns = vec![
            ALPN_PAIR.to_vec(),
            ALPN_PERSONAL.to_vec(),
            ALPN_TEAM.to_vec(),
        ];

        let endpoint = if loopback_test {
            Endpoint::builder(presets::Minimal)
                .secret_key(secret_key)
                .alpns(alpns)
                .relay_mode(RelayMode::Disabled)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0".parse::<SocketAddr>().expect("valid loopback addr"))
                .map_err(|e| format!("配置回环监听地址失败: {e}"))?
                .bind()
                .await
                .map_err(|e| format!("启动回环节点失败: {e}"))?
        } else if lan_only {
            Endpoint::builder(presets::Minimal)
                .secret_key(secret_key)
                .alpns(alpns)
                .relay_mode(RelayMode::Disabled)
                .bind()
                .await
                .map_err(|e| format!("启动局域网互联节点失败: {e}"))?
        } else {
            Endpoint::builder(presets::N0)
                .secret_key(secret_key)
                .alpns(alpns)
                .portmapper_config(PortmapperConfig::Disabled)
                .bind()
                .await
                .map_err(|e| format!("启动互联节点失败: {e}"))?
        };

        let mut mdns_task = None;
        if !loopback_test {
            if let Ok(mdns) = MdnsAddressLookup::builder()
                .service_name(MDNS_SERVICE_NAME)
                .advertise(true)
                .build(endpoint.id())
            {
                if let Ok(lookup) = endpoint.address_lookup() {
                    lookup.add(mdns.clone());
                }
                let lan_peers = self.lan_peers.clone();
                let mut events = mdns.subscribe().await;
                mdns_task = Some(tokio::spawn(async move {
                    while let Some(event) = events.next().await {
                        match event {
                            DiscoveryEvent::Discovered { endpoint_info, .. } => {
                                let addrs: Vec<SocketAddr> =
                                    endpoint_info.data.ip_addrs().copied().collect();
                                if let Ok(mut map) = lan_peers.write() {
                                    map.insert(endpoint_info.endpoint_id, addrs);
                                }
                            }
                            DiscoveryEvent::Expired { endpoint_id } => {
                                if let Ok(mut map) = lan_peers.write() {
                                    map.remove(&endpoint_id);
                                }
                            }
                            _ => {}
                        }
                    }
                }));
            }
        }

        let accept_task = spawn_accept_loop(
            endpoint.clone(),
            self.store.clone(),
            self.pending_tokens.clone(),
        );

        let mut guard = self.runtime.lock().await;
        *guard = Some(ActiveRuntime {
            endpoint,
            lan_only,
            accept_task,
            mdns_task,
        });
        Ok(())
    }

    async fn active_endpoint_and_mode(&self) -> Result<(Endpoint, bool), String> {
        let guard = self.runtime.lock().await;
        match guard.as_ref() {
            Some(rt) => Ok((rt.endpoint.clone(), rt.lan_only)),
            None => Err("设备互联服务未运行，请先开启互联开关".to_string()),
        }
    }

    pub async fn get_p2p_state(&self) -> Result<P2pState, String> {
        let (secret, device_name, enabled, lan_only) = self.load_secret_key()?;
        let my_id = secret.public();
        let endpoint_id = my_id.to_string();
        let short_id = my_id.fmt_short().to_string();

        let (running, listen_addrs) = {
            let guard = self.runtime.lock().await;
            if let Some(rt) = guard.as_ref() {
                let addr = rt.endpoint.addr();
                let mut list: Vec<String> =
                    addr.ip_addrs().map(|sock| sock.to_string()).collect();
                for relay in addr.relay_urls() {
                    list.push(relay.to_string());
                }
                (true, list)
            } else {
                (false, Vec::new())
            }
        };

        let peers_raw = self.lock_store()?.list_trusted_peers()?;
        let lan_online_ids: Vec<EndpointId> = self
            .lan_peers
            .read()
            .map(|m| m.keys().copied().collect())
            .unwrap_or_default();

        let peers = peers_raw
            .into_iter()
            .map(|p| {
                let parsed = EndpointId::from_str(&p.endpoint_id).ok();
                let short = parsed
                    .map(|id| id.fmt_short().to_string())
                    .unwrap_or_else(|| p.endpoint_id.chars().take(10).collect());
                let lan_online = parsed
                    .map(|id| lan_online_ids.contains(&id))
                    .unwrap_or(false);
                TrustedPeerView {
                    endpoint_id: p.endpoint_id,
                    short_id: short,
                    device_name: p.device_name,
                    role: p.role,
                    shared_projects: p.shared_projects,
                    addr_hints: p.addr_hints,
                    lan_online,
                    last_synced_at: p.last_synced_at,
                    last_sync_status: p.last_sync_status,
                    created_at: p.created_at,
                }
            })
            .collect();

        Ok(P2pState {
            enabled,
            lan_only,
            endpoint_id,
            short_id,
            device_name,
            running,
            listen_addrs,
            peers,
        })
    }

    pub async fn update_p2p_settings(
        &self,
        enabled: bool,
        lan_only: bool,
        device_name: String,
    ) -> Result<P2pState, String> {
        let cfg = self
            .lock_store()?
            .update_p2p_config(enabled, lan_only, &device_name)?;
        let bytes = decode_hex_32(&cfg.secret_key_hex)?;
        let secret = SecretKey::from_bytes(&bytes);

        if !cfg.enabled {
            self.stop_runtime().await;
        } else {
            let needs_rebind = {
                let guard = self.runtime.lock().await;
                match guard.as_ref() {
                    None => true,
                    Some(rt) => rt.lan_only != cfg.lan_only,
                }
            };
            if needs_rebind {
                self.bind_runtime(secret, cfg.lan_only, false).await?;
            }
        }

        self.get_p2p_state().await
    }

    pub async fn create_pairing_ticket(
        &self,
        role: String,
        projects: Option<Vec<String>>,
        space_mode: Option<String>,
        invitee_role: Option<String>,
    ) -> Result<PairingTicketInfo, String> {
        let clean_role = role.trim();
        if clean_role != "personal" && clean_role != "team" {
            return Err("配对角色仅支持 personal（我的个人设备）或 team（项目共享成员）".to_string());
        }

        let (clean_projects, clean_mode, clean_invitee_role) = if clean_role == "team" {
            let mut list: Vec<String> = Vec::new();
            for p in projects.unwrap_or_default() {
                let t = p.trim();
                if !t.is_empty() && !list.iter().any(|x| x == t) {
                    list.push(t.to_string());
                }
            }
            if list.is_empty() {
                return Err("邀请项目共享成员时，请至少选择 1 个共享项目".to_string());
            }
            let mode = match space_mode.as_deref().map(str::trim).unwrap_or("review") {
                "peer" => "peer".to_string(),
                _ => "review".to_string(),
            };
            let inv_role = if mode == "peer" {
                "maintainer".to_string()
            } else {
                match invitee_role.as_deref().map(str::trim).unwrap_or("member") {
                    "maintainer" => "maintainer".to_string(),
                    _ => "member".to_string(),
                }
            };
            // Ensure local project spaces exist on inviter's side
            {
                let store = self.lock_store()?;
                for proj in &list {
                    let _ = store.ensure_project_space_if_missing(proj, &mode, "maintainer");
                }
            }
            (list, mode, inv_role)
        } else {
            (Vec::new(), String::new(), String::new())
        };

        let (endpoint, lan_only) = self.active_endpoint_and_mode().await?;
        let addr = endpoint.addr();
        let raw_addrs: Vec<SocketAddr> = addr.ip_addrs().copied().collect();
        let default_v4 = detect_default_outbound_ipv4();
        let (selected_v4, selected_v6) = select_ticket_addrs(&raw_addrs, lan_only, default_v4);
        let relay_url = if lan_only {
            None
        } else {
            addr.relay_urls().next().map(|u| u.to_string())
        };

        let token_bytes_full = SecretKey::generate().to_bytes();
        let mut token_bytes = [0u8; 16];
        token_bytes.copy_from_slice(&token_bytes_full[..16]);
        let token = encode_hex(&token_bytes);
        let expires_instant = Instant::now() + Duration::from_secs(PAIRING_TOKEN_TTL_SECS);
        let expires_at_dt = Local::now() + chrono::Duration::seconds(PAIRING_TOKEN_TTL_SECS as i64);
        let expires_at = expires_at_dt.format("%Y-%m-%d %H:%M:%S").to_string();

        {
            let mut map = self
                .pending_tokens
                .lock()
                .map_err(|_| "配对令牌锁异常".to_string())?;
            let now_inst = Instant::now();
            map.retain(|_, v| v.expires_at > now_inst);
            map.insert(
                token,
                PendingPairingToken {
                    role: clean_role.to_string(),
                    projects: clean_projects.clone(),
                    space_mode: clean_mode.clone(),
                    invitee_role: clean_invitee_role.clone(),
                    expires_at: expires_instant,
                },
            );
        }

        let ticket = encode_pairing_ticket(
            endpoint.id().as_bytes(),
            &token_bytes,
            &selected_v4,
            &selected_v6,
            relay_url.as_deref(),
        )?;

        Ok(PairingTicketInfo {
            ticket,
            role: clean_role.to_string(),
            projects: clean_projects,
            space_mode: clean_mode,
            invitee_role: clean_invitee_role,
            expires_at,
        })
    }

    pub async fn accept_pairing_ticket(&self, ticket_str: String) -> Result<SyncPeerResult, String> {
        let payload = decode_pairing_ticket(&ticket_str)?;

        let (endpoint, lan_only) = self.active_endpoint_and_mode().await?;
        let peer_id = EndpointId::from_str(&payload.endpoint_id)
            .map_err(|e| format!("配对码中的节点标识无效: {e}"))?;
        if peer_id == endpoint.id() {
            return Err("不能与当前本机配对，请在另一台设备上粘贴该配对码".to_string());
        }

        let mut target_hints = payload.ip_addrs.clone();
        if let Some(ref relay) = payload.relay_url {
            if !relay.trim().is_empty() {
                target_hints.push(relay.trim().to_string());
            }
        }
        let target_addr = self.build_endpoint_addr(peer_id, &target_hints, lan_only);

        let local_cfg = self.lock_store()?.get_p2p_config()?;
        let my_addr = endpoint.addr();
        let my_ip_addrs: Vec<String> = my_addr.ip_addrs().map(|s| s.to_string()).collect();
        let my_relay_url = if lan_only {
            None
        } else {
            my_addr.relay_urls().next().map(|u| u.to_string())
        };

        let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(target_addr, ALPN_PAIR))
            .await
            .map_err(|_| "连接配对设备超时，请确认对方已开启 Sevo 且网络可达".to_string())?
            .map_err(|e| format!("连接配对设备失败: {e}"))?;

        let req = PairRequest {
            token: payload.token,
            device_name: local_cfg.device_name,
            ip_addrs: my_ip_addrs,
            relay_url: my_relay_url,
        };
        let req_bytes = serde_json::to_vec(&req).map_err(|e| format!("编码配对请求失败: {e}"))?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("建立配对数据流失败: {e}"))?;
        timeout(STREAM_IO_TIMEOUT, send.write_all(&req_bytes))
            .await
            .map_err(|_| "发送配对请求超时".to_string())?
            .map_err(|e| format!("发送配对请求失败: {e}"))?;
        send.finish()
            .map_err(|e| format!("结束配对请求流失败: {e}"))?;

        let resp_bytes = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES))
            .await
            .map_err(|_| "等待对端配对响应超时".to_string())?
            .map_err(|e| format!("读取对端配对响应失败: {e}"))?;
        conn.close(0u32.into(), b"pair_done");

        let resp: PairResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("解析对端配对响应失败: {e}"))?;
        if !resp.accepted {
            return Err(resp
                .error
                .unwrap_or_else(|| "对端拒绝了本次配对请求".to_string()));
        }

        let mut saved_hints = payload.ip_addrs;
        saved_hints.extend(resp.server_ip_addrs);
        if let Some(relay) = resp.server_relay_url.or(payload.relay_url) {
            if !relay.trim().is_empty() {
                saved_hints.push(relay);
            }
        }
        let server_name = if !resp.server_device_name.trim().is_empty() {
            resp.server_device_name
        } else {
            "已配对设备".to_string()
        };
        let assigned_role = if resp.assigned_role == "personal" || resp.assigned_role == "team" {
            resp.assigned_role
        } else {
            "personal".to_string()
        };
        let assigned_projects = if assigned_role == "team" {
            resp.assigned_projects.clone()
        } else {
            Vec::new()
        };

        {
            let store = self.lock_store()?;
            store.upsert_trusted_peer(
                &peer_id.to_string(),
                &server_name,
                &assigned_role,
                &assigned_projects,
                &saved_hints,
                "已配对",
            )?;
            if assigned_role == "team" {
                let mode = if resp.space_mode == "peer" {
                    "peer"
                } else {
                    "review"
                };
                let local_role = if mode == "peer" || resp.invitee_role == "maintainer" {
                    "maintainer"
                } else {
                    "member"
                };
                for proj in &assigned_projects {
                    let _ = store.upsert_project_space(proj, mode, local_role);
                }
            }
        }

        // Immediately trigger an initial sync after mutual trust is established
        self.sync_peer(peer_id.to_string()).await
    }

    pub async fn sync_peer(&self, endpoint_id: String) -> Result<SyncPeerResult, String> {
        let peer = self
            .lock_store()?
            .get_trusted_peer(&endpoint_id)?
            .ok_or_else(|| format!("未找到已配对设备: {endpoint_id}"))?;

        let (endpoint, lan_only) = self.active_endpoint_and_mode().await?;
        let peer_id = EndpointId::from_str(&peer.endpoint_id)
            .map_err(|e| format!("已保存的节点标识无效: {e}"))?;

        let result = if peer.role == "personal" {
            self.run_personal_sync(&endpoint, lan_only, peer_id, &peer)
                .await
        } else {
            self.run_team_sync(&endpoint, lan_only, peer_id, &peer)
                .await
        };

        match result {
            Ok(res) => Ok(res),
            Err(err_msg) => {
                let fail_status = format!("同步失败：{}", truncate_status(&err_msg, 48));
                let _ = self.lock_store().and_then(|s| {
                    s.update_peer_sync_status(&peer.endpoint_id, &fail_status, false, None)
                });
                Ok(SyncPeerResult {
                    endpoint_id: peer.endpoint_id,
                    device_name: peer.device_name,
                    role: peer.role,
                    ok: false,
                    message: err_msg,
                    pulled_notes: 0,
                    pushed_notes: 0,
                    conflict_proposals: 0,
                    synced_habits: 0,
                    delivered_inbox_items: 0,
                    synced_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                })
            }
        }
    }

    pub async fn sync_all_peers(&self) -> Result<Vec<SyncPeerResult>, String> {
        let peers = self.lock_store()?.list_trusted_peers()?;
        let mut results = Vec::with_capacity(peers.len());
        for peer in peers {
            let res = self.sync_peer(peer.endpoint_id).await?;
            results.push(res);
        }
        Ok(results)
    }

    pub async fn remove_trusted_peer(&self, endpoint_id: String) -> Result<P2pState, String> {
        self.lock_store()?.remove_trusted_peer(&endpoint_id)?;
        self.get_p2p_state().await
    }

    pub async fn update_peer_shared_projects(
        &self,
        endpoint_id: String,
        projects: Vec<String>,
    ) -> Result<P2pState, String> {
        {
            let store = self.lock_store()?;
            store.update_peer_shared_projects(&endpoint_id, &projects)?;
            for proj in &projects {
                let _ = store.ensure_project_space_if_missing(proj, "review", "maintainer");
            }
        }
        self.get_p2p_state().await
    }

    fn build_endpoint_addr(
        &self,
        peer_id: EndpointId,
        addr_hints: &[String],
        lan_only: bool,
    ) -> EndpointAddr {
        let mut addr = EndpointAddr::new(peer_id);
        if let Ok(lan_map) = self.lan_peers.read() {
            if let Some(socks) = lan_map.get(&peer_id) {
                for sock in socks {
                    addr = addr.with_ip_addr(*sock);
                }
            }
        }
        for hint in addr_hints {
            let trimmed = hint.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(sock) = trimmed.parse::<SocketAddr>() {
                addr = addr.with_ip_addr(sock);
            } else if !lan_only {
                if let Ok(relay) = trimmed.parse::<RelayUrl>() {
                    addr = addr.with_relay_url(relay);
                }
            }
        }
        addr
    }

    async fn run_personal_sync(
        &self,
        endpoint: &Endpoint,
        lan_only: bool,
        peer_id: EndpointId,
        peer: &TrustedPeer,
    ) -> Result<SyncPeerResult, String> {
        let target_addr = self.build_endpoint_addr(peer_id, &peer.addr_hints, lan_only);
        let local_snapshot = self.lock_store()?.export_personal_sync_snapshot()?;

        let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(target_addr, ALPN_PERSONAL))
            .await
            .map_err(|_| "连接个人设备超时".to_string())?
            .map_err(|e| format!("连接个人设备失败: {e}"))?;

        let req_bytes = serde_json::to_vec(&PersonalSyncRequest {
            snapshot: local_snapshot,
        })
        .map_err(|e| format!("编码个人同步包失败: {e}"))?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("建立个人同步流失败: {e}"))?;
        timeout(STREAM_IO_TIMEOUT, send.write_all(&req_bytes))
            .await
            .map_err(|_| "发送个人同步包超时".to_string())?
            .map_err(|e| format!("发送个人同步包失败: {e}"))?;
        send.finish()
            .map_err(|e| format!("结束个人同步发送流失败: {e}"))?;

        let resp_bytes = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES))
            .await
            .map_err(|_| "接收个人同步响应超时".to_string())?
            .map_err(|e| format!("接收个人同步响应失败: {e}"))?;
        conn.close(0u32.into(), b"personal_sync_done");

        let resp: PersonalSyncResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("解析个人同步响应失败: {e}"))?;

        let local_apply = self
            .lock_store()?
            .apply_personal_sync_snapshot(&peer.device_name, &resp.snapshot)?;

        let pulled_notes =
            local_apply.added_notes + local_apply.updated_notes + local_apply.deleted_notes;
        let pushed_notes =
            resp.peer_added_notes + resp.peer_updated_notes + resp.peer_deleted_notes;
        let synced_habits = local_apply.added_habits + resp.peer_added_habits;
        let conflict_proposals = local_apply.conflict_proposals;

        let status_text = if conflict_proposals > 0 {
            format!("已同步（{conflict_proposals} 篇并发冲突待确认）")
        } else if pulled_notes > 0 || pushed_notes > 0 || synced_habits > 0 {
            format!("同步完成（拉取 {pulled_notes} / 推送 {pushed_notes}）")
        } else {
            "已是最新".to_string()
        };

        self.lock_store()?.update_peer_sync_status(
            &peer.endpoint_id,
            &status_text,
            true,
            None,
        )?;

        Ok(SyncPeerResult {
            endpoint_id: peer.endpoint_id.clone(),
            device_name: peer.device_name.clone(),
            role: peer.role.clone(),
            ok: true,
            message: status_text,
            pulled_notes,
            pushed_notes,
            conflict_proposals,
            synced_habits,
            delivered_inbox_items: 0,
            synced_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        })
    }

    async fn run_team_sync(
        &self,
        endpoint: &Endpoint,
        lan_only: bool,
        peer_id: EndpointId,
        peer: &TrustedPeer,
    ) -> Result<SyncPeerResult, String> {
        if peer.shared_projects.is_empty() {
            return Err("尚未为该协作设备授权共享项目，请先勾选至少一个项目".to_string());
        }
        let target_addr = self.build_endpoint_addr(peer_id, &peer.addr_hints, lan_only);

        let (
            local_device_name,
            local_shared_projects,
            local_maintainer_projects,
            local_peer_mode_projects,
            local_team_notes,
            local_queued_inbox,
            local_project_identities,
        ) = {
            let store = self.lock_store()?;
            let device_name = store.get_p2p_config()?.device_name;
            let allowed = peer.shared_projects.clone();
            let (all_maintainers, all_peer_modes) = store.list_maintainer_and_peer_projects()?;
            let maintainer_projects: Vec<String> = all_maintainers
                .into_iter()
                .filter(|p| allowed.iter().any(|a| a == p))
                .collect();
            let peer_mode_projects: Vec<String> = all_peer_modes
                .into_iter()
                .filter(|p| allowed.iter().any(|a| a == p))
                .collect();
            let team_notes = store.export_team_notes_for_projects(Some(&allowed))?;
            // Only send queued inbox items for projects where local device is NOT a maintainer
            let submit_projects: Vec<String> = allowed
                .iter()
                .filter(|p| !maintainer_projects.iter().any(|m| m == *p))
                .cloned()
                .collect();
            let queued_inbox = store.list_queued_team_inbox_for_projects(&submit_projects)?;
            let project_identities = store
                .list_project_identities_for_projects(&allowed)
                .unwrap_or_default();
            (
                device_name,
                allowed,
                maintainer_projects,
                peer_mode_projects,
                team_notes,
                queued_inbox,
                project_identities,
            )
        };

        let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(target_addr, ALPN_TEAM))
            .await
            .map_err(|_| "连接协作节点超时".to_string())?
            .map_err(|e| format!("连接协作节点失败: {e}"))?;

        let req_bytes = serde_json::to_vec(&TeamSyncRequest {
            device_name: local_device_name,
            shared_projects: local_shared_projects.clone(),
            maintainer_projects: local_maintainer_projects.clone(),
            peer_mode_projects: local_peer_mode_projects.clone(),
            team_notes: local_team_notes,
            queued_inbox: local_queued_inbox,
            project_identities: local_project_identities,
        })
        .map_err(|e| format!("编码项目协作同步请求失败: {e}"))?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("建立项目协作同步流失败: {e}"))?;
        timeout(STREAM_IO_TIMEOUT, send.write_all(&req_bytes))
            .await
            .map_err(|_| "发送项目协作同步请求超时".to_string())?
            .map_err(|e| format!("发送项目协作同步请求失败: {e}"))?;
        send.finish()
            .map_err(|e| format!("结束项目协作同步发送流失败: {e}"))?;

        let resp_bytes = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES))
            .await
            .map_err(|_| "接收项目协作同步响应超时".to_string())?
            .map_err(|e| format!("接收项目协作同步响应失败: {e}"))?;
        conn.close(0u32.into(), b"team_sync_done");

        let resp: TeamSyncResponse = serde_json::from_slice(&resp_bytes)
            .map_err(|e| format!("解析项目协作同步响应失败: {e}"))?;

        let effective_projects: Vec<String> = local_shared_projects
            .iter()
            .filter(|p| resp.shared_projects.iter().any(|rp| rp == *p))
            .cloned()
            .collect();
        let mut peer_mode_union = local_peer_mode_projects.clone();
        for p in &resp.peer_mode_projects {
            if effective_projects.iter().any(|ep| ep == p) && !peer_mode_union.iter().any(|x| x == p)
            {
                peer_mode_union.push(p.clone());
            }
        }

        let (pulled_notes, conflict_proposals, delivered_inbox_items) = {
            let store = self.lock_store()?;
            if !resp.project_identities.is_empty() {
                let _ = store.apply_synced_project_identities(
                    &resp.project_identities,
                    Some(&effective_projects),
                );
            }
            let apply_report = store.apply_team_notes_for_projects(
                &resp.team_notes,
                Some(&effective_projects),
                &peer_mode_union,
                &peer.device_name,
            )?;
            let delivered = if !resp.accepted_inbox_ids.is_empty() {
                store.mark_team_inbox_items_delivered(&resp.accepted_inbox_ids)?;
                resp.accepted_inbox_ids.len()
            } else {
                0
            };
            let local_accept_projects: Vec<String> = local_maintainer_projects
                .iter()
                .filter(|p| effective_projects.iter().any(|ep| ep == *p))
                .cloned()
                .collect();
            if !local_accept_projects.is_empty() && !resp.remote_queued_inbox.is_empty() {
                let _ = store.receive_team_inbox_items_for_projects(
                    &resp.remote_queued_inbox,
                    &local_accept_projects,
                    &resp.device_name,
                )?;
            }
            (
                apply_report.added_notes + apply_report.updated_notes,
                apply_report.conflict_proposals,
                delivered,
            )
        };

        let status_text = if conflict_proposals > 0 {
            format!("项目同步完成（{conflict_proposals} 篇并发冲突待确认）")
        } else if pulled_notes > 0 || delivered_inbox_items > 0 {
            format!("项目同步完成（更新 {pulled_notes} 篇 / 投递 {delivered_inbox_items} 篇）")
        } else if effective_projects.is_empty() {
            "双方暂无重叠的授权共享项目".to_string()
        } else {
            "项目共享知识已是最新".to_string()
        };

        self.lock_store()?.update_peer_sync_status(
            &peer.endpoint_id,
            &status_text,
            true,
            None,
        )?;

        Ok(SyncPeerResult {
            endpoint_id: peer.endpoint_id.clone(),
            device_name: peer.device_name.clone(),
            role: peer.role.clone(),
            ok: true,
            message: status_text,
            pulled_notes,
            pushed_notes: 0,
            conflict_proposals,
            synced_habits: 0,
            delivered_inbox_items,
            synced_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        })
    }

    /// Test helper: explicitly dial `ALPN_PERSONAL` to verify permission rejection for `team` peers.
    #[cfg(test)]
    pub(crate) async fn attempt_raw_personal_sync(&self, endpoint_id: &str) -> Result<PersonalSyncSnapshot, String> {
        let peer = self
            .lock_store()?
            .get_trusted_peer(endpoint_id)?
            .ok_or_else(|| format!("未找到设备: {endpoint_id}"))?;
        let (endpoint, lan_only) = self.active_endpoint_and_mode().await?;
        let peer_id = EndpointId::from_str(&peer.endpoint_id)
            .map_err(|e| format!("无效节点标识: {e}"))?;
        let target_addr = self.build_endpoint_addr(peer_id, &peer.addr_hints, lan_only);
        let local_snapshot = self.lock_store()?.export_personal_sync_snapshot()?;

        let conn = timeout(CONNECT_TIMEOUT, endpoint.connect(target_addr, ALPN_PERSONAL))
            .await
            .map_err(|_| "连接超时".to_string())?
            .map_err(|e| format!("连接被拒绝: {e}"))?;
        let req_bytes = serde_json::to_vec(&PersonalSyncRequest {
            snapshot: local_snapshot,
        })
        .map_err(|e| format!("编码失败: {e}"))?;

        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("打开个人流被拒绝: {e}"))?;
        send.write_all(&req_bytes)
            .await
            .map_err(|e| format!("发送个人同步包被拒绝: {e}"))?;
        send.finish()
            .map_err(|e| format!("结束流失败: {e}"))?;
        let resp_bytes = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES))
            .await
            .map_err(|_| "读取响应超时".to_string())?
            .map_err(|e| format!("个人同步访问被拒绝: {e}"))?;
        conn.close(0u32.into(), b"done");

        let resp: PersonalSyncResponse =
            serde_json::from_slice(&resp_bytes).map_err(|e| format!("解析失败: {e}"))?;
        Ok(resp.snapshot)
    }
}

fn spawn_accept_loop(
    endpoint: Endpoint,
    store: Arc<StdMutex<SevoStore>>,
    pending_tokens: Arc<StdMutex<HashMap<String, PendingPairingToken>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(incoming) = endpoint.accept().await {
            let endpoint_cloned = endpoint.clone();
            let store_cloned = store.clone();
            let tokens_cloned = pending_tokens.clone();
            tokio::spawn(async move {
                let conn = match incoming.await {
                    Ok(c) => c,
                    Err(_) => return,
                };
                match conn.alpn() {
                    ALPN_PAIR => {
                        handle_pair_connection(conn, endpoint_cloned, store_cloned, tokens_cloned)
                            .await;
                    }
                    ALPN_PERSONAL => {
                        handle_personal_connection(conn, store_cloned).await;
                    }
                    ALPN_TEAM => {
                        handle_team_connection(conn, store_cloned).await;
                    }
                    _ => {
                        conn.close(404u32.into(), b"unsupported alpn");
                    }
                }
            });
        }
    })
}

async fn handle_pair_connection(
    conn: Connection,
    endpoint: Endpoint,
    store: Arc<StdMutex<SevoStore>>,
    pending_tokens: Arc<StdMutex<HashMap<String, PendingPairingToken>>>,
) {
    let remote_id = conn.remote_id();
    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return;
    };
    let Ok(Ok(req_bytes)) = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES)).await
    else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<PairRequest>(&req_bytes) else {
        conn.close(400u32.into(), b"invalid pair request");
        return;
    };

    let (server_device_name, lan_only) = store
        .lock()
        .ok()
        .and_then(|s| s.get_p2p_config().ok())
        .map(|c| (c.device_name, c.lan_only))
        .unwrap_or_else(|| ("Sevo Desktop".to_string(), false));

    let consumed_token = pending_tokens.lock().ok().and_then(|mut map| {
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.remove(req.token.trim())
    });

    let my_addr = endpoint.addr();
    let server_ip_addrs: Vec<String> = my_addr.ip_addrs().map(|s| s.to_string()).collect();
    let server_relay_url = if lan_only {
        None
    } else {
        my_addr.relay_urls().next().map(|u| u.to_string())
    };

    let resp = match consumed_token {
        Some(entry) if entry.expires_at > Instant::now() => {
            let mut client_hints = req.ip_addrs;
            if let Some(relay) = req.relay_url {
                if !relay.trim().is_empty() {
                    client_hints.push(relay);
                }
            }
            let save_res = store.lock().map_err(|_| "锁异常".to_string()).and_then(|s| {
                s.upsert_trusted_peer(
                    &remote_id.to_string(),
                    &req.device_name,
                    &entry.role,
                    &entry.projects,
                    &client_hints,
                    "已配对",
                )
            });
            match save_res {
                Ok(_) => PairResponse {
                    accepted: true,
                    error: None,
                    server_device_name,
                    assigned_role: entry.role,
                    assigned_projects: entry.projects,
                    space_mode: entry.space_mode,
                    invitee_role: entry.invitee_role,
                    server_ip_addrs,
                    server_relay_url,
                },
                Err(err) => PairResponse {
                    accepted: false,
                    error: Some(format!("保存互信记录失败: {err}")),
                    server_device_name,
                    assigned_role: String::new(),
                    assigned_projects: Vec::new(),
                    space_mode: String::new(),
                    invitee_role: String::new(),
                    server_ip_addrs: Vec::new(),
                    server_relay_url: None,
                },
            }
        }
        _ => PairResponse {
            accepted: false,
            error: Some("配对码无效、已使用或已超过 15 分钟有效期，请重新生成".to_string()),
            server_device_name,
            assigned_role: String::new(),
            assigned_projects: Vec::new(),
            space_mode: String::new(),
            invitee_role: String::new(),
            server_ip_addrs: Vec::new(),
            server_relay_url: None,
        },
    };

    if let Ok(resp_bytes) = serde_json::to_vec(&resp) {
        if matches!(
            timeout(STREAM_IO_TIMEOUT, send.write_all(&resp_bytes)).await,
            Ok(Ok(()))
        ) {
            let _ = send.finish();
            let _ = timeout(STREAM_IO_TIMEOUT, send.stopped()).await;
            let _ = timeout(CLOSE_DRAIN_TIMEOUT, conn.closed()).await;
        }
    }
}

async fn handle_personal_connection(conn: Connection, store: Arc<StdMutex<SevoStore>>) {
    let remote_id_str = conn.remote_id().to_string();

    // Hard permission isolation: ONLY trusted peers with role == "personal" are allowed
    let peer = store
        .lock()
        .ok()
        .and_then(|s| s.get_trusted_peer(&remote_id_str).ok())
        .flatten();
    let Some(peer) = peer else {
        conn.close(403u32.into(), b"forbidden");
        return;
    };
    if peer.role != "personal" {
        conn.close(403u32.into(), b"forbidden");
        return;
    }

    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return;
    };
    let Ok(Ok(req_bytes)) = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES)).await
    else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<PersonalSyncRequest>(&req_bytes) else {
        conn.close(400u32.into(), b"invalid personal sync payload");
        return;
    };

    let response = {
        let Ok(guard) = store.lock() else {
            conn.close(500u32.into(), b"store lock error");
            return;
        };
        let Ok(local_snapshot) = guard.export_personal_sync_snapshot() else {
            conn.close(500u32.into(), b"export failed");
            return;
        };
        let Ok(apply_report) = guard.apply_personal_sync_snapshot(&peer.device_name, &req.snapshot)
        else {
            conn.close(500u32.into(), b"apply failed");
            return;
        };

        let changed_notes =
            apply_report.added_notes + apply_report.updated_notes + apply_report.deleted_notes;
        let status_text = if apply_report.conflict_proposals > 0 {
            format!("已同步（{} 篇并发冲突待确认）", apply_report.conflict_proposals)
        } else if changed_notes + apply_report.added_habits > 0 {
            if apply_report.deleted_notes > 0
                && apply_report.added_notes + apply_report.updated_notes == 0
            {
                format!("已同步 · 清理 {} 篇已删除笔记", apply_report.deleted_notes)
            } else if apply_report.deleted_notes > 0 {
                format!(
                    "已同步 · 收到 {} 篇笔记，清理 {} 篇",
                    apply_report.added_notes + apply_report.updated_notes,
                    apply_report.deleted_notes
                )
            } else {
                format!(
                    "已同步（收到 {} 篇笔记）",
                    apply_report.added_notes + apply_report.updated_notes
                )
            }
        } else {
            "已是最新".to_string()
        };
        let _ = guard.update_peer_sync_status(&remote_id_str, &status_text, true, None);

        PersonalSyncResponse {
            snapshot: local_snapshot,
            peer_added_notes: apply_report.added_notes,
            peer_updated_notes: apply_report.updated_notes,
            peer_conflict_proposals: apply_report.conflict_proposals,
            peer_added_habits: apply_report.added_habits,
            peer_deleted_notes: apply_report.deleted_notes,
        }
    };

    if let Ok(resp_bytes) = serde_json::to_vec(&response) {
        if matches!(
            timeout(STREAM_IO_TIMEOUT, send.write_all(&resp_bytes)).await,
            Ok(Ok(()))
        ) {
            let _ = send.finish();
            let _ = timeout(STREAM_IO_TIMEOUT, send.stopped()).await;
            let _ = timeout(CLOSE_DRAIN_TIMEOUT, conn.closed()).await;
        }
    }
}

async fn handle_team_connection(conn: Connection, store: Arc<StdMutex<SevoStore>>) {
    let remote_id_str = conn.remote_id().to_string();

    // Both `personal` and `team` trusted peers are allowed on the team channel.
    let peer = store
        .lock()
        .ok()
        .and_then(|s| s.get_trusted_peer(&remote_id_str).ok())
        .flatten();
    let Some(peer) = peer else {
        conn.close(403u32.into(), b"forbidden");
        return;
    };

    let Ok((mut send, mut recv)) = conn.accept_bi().await else {
        return;
    };
    let Ok(Ok(req_bytes)) = timeout(STREAM_IO_TIMEOUT, recv.read_to_end(MAX_FRAME_BYTES)).await
    else {
        return;
    };
    let Ok(req) = serde_json::from_slice::<TeamSyncRequest>(&req_bytes) else {
        conn.close(400u32.into(), b"invalid team sync payload");
        return;
    };

    // Strict boundary: ONLY touch `scope == 'team'` notes and `team_inbox`
    // within the intersection of locally authorized projects and peer's shared projects.
    // Never reads personal notes, clues, or personal habits, and never leaks unauthorized projects.
    let response = {
        let Ok(guard) = store.lock() else {
            conn.close(500u32.into(), b"store lock error");
            return;
        };
        let server_device_name = guard
            .get_p2p_config()
            .map(|c| c.device_name)
            .unwrap_or_else(|_| "Sevo Desktop".to_string());
        let (all_maintainers, all_peer_modes) = guard
            .list_maintainer_and_peer_projects()
            .unwrap_or_default();

        let effective_projects: Vec<String> = if peer.role == "personal" {
            req.shared_projects.clone()
        } else {
            peer.shared_projects
                .iter()
                .filter(|p| req.shared_projects.iter().any(|rp| rp == *p))
                .cloned()
                .collect()
        };

        let server_maintainer_projects: Vec<String> = all_maintainers
            .into_iter()
            .filter(|p| effective_projects.iter().any(|ep| ep == p))
            .collect();
        let mut peer_mode_union: Vec<String> = all_peer_modes
            .into_iter()
            .filter(|p| effective_projects.iter().any(|ep| ep == p))
            .collect();
        for p in &req.peer_mode_projects {
            if effective_projects.iter().any(|ep| ep == p) && !peer_mode_union.iter().any(|x| x == p)
            {
                peer_mode_union.push(p.clone());
            }
        }

        let Ok(server_team_notes) =
            guard.export_team_notes_for_projects(Some(&effective_projects))
        else {
            conn.close(500u32.into(), b"export team notes failed");
            return;
        };

        if !req.project_identities.is_empty() {
            let _ = guard.apply_synced_project_identities(
                &req.project_identities,
                Some(&effective_projects),
            );
        }
        let server_project_identities = guard
            .list_project_identities_for_projects(&effective_projects)
            .unwrap_or_default();

        let apply_report = guard
            .apply_team_notes_for_projects(
                &req.team_notes,
                Some(&effective_projects),
                &peer_mode_union,
                &peer.device_name,
            )
            .unwrap_or_default();

        let accepted_inbox_ids = if !server_maintainer_projects.is_empty() && !req.queued_inbox.is_empty()
        {
            guard
                .receive_team_inbox_items_for_projects(
                    &req.queued_inbox,
                    &server_maintainer_projects,
                    &req.device_name,
                )
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        // Projects where peer is maintainer and server is NOT maintainer -> send server's queued inbox items
        let submit_to_peer_projects: Vec<String> = effective_projects
            .iter()
            .filter(|p| {
                req.maintainer_projects.iter().any(|rm| rm == *p)
                    && !server_maintainer_projects.iter().any(|sm| sm == *p)
            })
            .cloned()
            .collect();
        let remote_queued_inbox = if !submit_to_peer_projects.is_empty() {
            guard
                .list_queued_team_inbox_for_projects(&submit_to_peer_projects)
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let received_notes = apply_report.added_notes + apply_report.updated_notes;
        let status_text = if apply_report.conflict_proposals > 0 {
            format!(
                "项目同步完成（{} 篇并发冲突待确认）",
                apply_report.conflict_proposals
            )
        } else if !accepted_inbox_ids.is_empty() || received_notes > 0 {
            format!(
                "项目同步完成（收稿 {} 篇 / 更新 {} 篇）",
                accepted_inbox_ids.len(),
                received_notes
            )
        } else {
            "项目共享知识已是最新".to_string()
        };
        let _ = guard.update_peer_sync_status(&remote_id_str, &status_text, true, None);

        TeamSyncResponse {
            device_name: server_device_name,
            shared_projects: effective_projects,
            maintainer_projects: server_maintainer_projects,
            peer_mode_projects: peer_mode_union,
            team_notes: server_team_notes,
            accepted_inbox_ids,
            remote_queued_inbox,
            project_identities: server_project_identities,
        }
    };

    if let Ok(resp_bytes) = serde_json::to_vec(&response) {
        if matches!(
            timeout(STREAM_IO_TIMEOUT, send.write_all(&resp_bytes)).await,
            Ok(Ok(()))
        ) {
            let _ = send.finish();
            let _ = timeout(STREAM_IO_TIMEOUT, send.stopped()).await;
            let _ = timeout(CLOSE_DRAIN_TIMEOUT, conn.closed()).await;
        }
    }
}

/// Detect the primary outbound IPv4 via OS kernel routing table (zero packets sent on the wire).
fn detect_default_outbound_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    for probe in ["223.5.5.5:53", "1.1.1.1:53"] {
        if sock.connect(probe).is_ok() {
            if let Ok(SocketAddr::V4(local)) = sock.local_addr() {
                let ip = *local.ip();
                if !ip.is_unspecified() && !ip.is_loopback() && !ip.is_link_local() {
                    return Some(ip);
                }
            }
        }
    }
    None
}

fn classify_v4_priority(ip: Ipv4Addr, default_v4: Option<Ipv4Addr>) -> Option<u8> {
    let o = ip.octets();
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
    {
        return None;
    }
    // RFC 2544 benchmark range (198.18.0.0/15), commonly used by local proxy TUN interfaces (e.g. Clash/Mihomo)
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return None;
    }
    // P0: matches OS primary default-route interface IPv4
    if default_v4 == Some(ip) {
        return Some(0);
    }
    // P1: RFC1918 LAN private ranges excluding Docker default bridge (172.17.0.0/16)
    let is_docker_bridge = o[0] == 172 && o[1] == 17;
    if o[0] == 192 && o[1] == 168 {
        return Some(1);
    }
    if o[0] == 10 {
        return Some(1);
    }
    if o[0] == 172 && (16..=31).contains(&o[1]) && !is_docker_bridge {
        return Some(1);
    }
    // P2: CGNAT / Tailscale / ZeroTier (100.64.0.0/10) or globally routable public IPv4
    let is_cgnat = o[0] == 100 && (o[1] & 0xc0) == 64;
    if is_cgnat || !ip.is_private() {
        return Some(2);
    }
    // P3: Docker default bridge or other private fallbacks
    Some(3)
}

fn classify_v6_priority(ip: Ipv6Addr) -> Option<u8> {
    let seg = ip.segments();
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return None;
    }
    // Link-local fe80::/10 is not usable across machines without an interface scope ID
    if (seg[0] & 0xffc0) == 0xfe80 {
        return None;
    }
    // Documentation 2001:db8::/32
    if seg[0] == 0x2001 && seg[1] == 0x0db8 {
        return None;
    }
    // P2: Global unicast 2000::/3
    if (seg[0] & 0xe000) == 0x2000 {
        return Some(2);
    }
    // P3: Unique local fc00::/7
    if (seg[0] & 0xfe00) == 0xfc00 {
        return Some(3);
    }
    None
}

/// Filter, deduplicate, and rank endpoint socket addresses for compact pairing tickets.
/// - Default relay mode: up to 2 IPv4 + up to 1 global unicast IPv6
/// - LAN-only mode: up to 4 IPv4 + up to 1 IPv6 (including ULA)
/// - Loopback-only environments (e.g. unit tests): preserve loopback fallback
fn select_ticket_addrs(
    raw_addrs: &[SocketAddr],
    lan_only: bool,
    default_v4: Option<Ipv4Addr>,
) -> (Vec<SocketAddrV4>, Vec<SocketAddrV6>) {
    let mut seen = HashSet::new();
    let mut v4_scored: Vec<(u8, usize, SocketAddrV4)> = Vec::new();
    let mut v6_scored: Vec<(u8, usize, SocketAddrV6)> = Vec::new();
    let mut loopback_v4: Option<SocketAddrV4> = None;
    let mut loopback_v6: Option<SocketAddrV6> = None;

    for (idx, sock) in raw_addrs.iter().copied().enumerate() {
        if !seen.insert(sock) {
            continue;
        }
        match sock {
            SocketAddr::V4(v4) => {
                if v4.ip().is_loopback() {
                    if loopback_v4.is_none() {
                        loopback_v4 = Some(v4);
                    }
                    continue;
                }
                if let Some(prio) = classify_v4_priority(*v4.ip(), default_v4) {
                    v4_scored.push((prio, idx, v4));
                }
            }
            SocketAddr::V6(v6) => {
                if v6.ip().is_loopback() {
                    if loopback_v6.is_none() {
                        loopback_v6 = Some(v6);
                    }
                    continue;
                }
                if let Some(prio) = classify_v6_priority(*v6.ip()) {
                    // In relay mode, skip ULA IPv6 to keep ticket short (mDNS + Relay handle LAN/NAT)
                    if lan_only || prio <= 2 {
                        v6_scored.push((prio, idx, v6));
                    }
                }
            }
        }
    }

    v4_scored.sort_by_key(|(prio, idx, _)| (*prio, *idx));
    v6_scored.sort_by_key(|(prio, idx, _)| (*prio, *idx));

    let max_v4 = if lan_only { 4 } else { 2 };
    let max_v6 = 1;

    let mut out_v4: Vec<SocketAddrV4> = v4_scored
        .into_iter()
        .take(max_v4)
        .map(|(_, _, addr)| addr)
        .collect();
    let mut out_v6: Vec<SocketAddrV6> = v6_scored
        .into_iter()
        .take(max_v6)
        .map(|(_, _, addr)| addr)
        .collect();

    if out_v4.is_empty() && out_v6.is_empty() {
        if let Some(lb) = loopback_v4 {
            out_v4.push(lb);
        } else if let Some(lb) = loopback_v6 {
            out_v6.push(lb);
        }
    }

    (out_v4, out_v6)
}

fn compact_relay_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let host_only = rest.trim_end_matches('/');
        if !host_only.contains('/') && !host_only.contains('?') && !host_only.contains('#') {
            return host_only.to_string();
        }
    }
    trimmed.to_string()
}

fn expand_relay_url(compact: &str) -> String {
    let trimmed = compact.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}/")
    }
}

fn encode_pairing_ticket(
    endpoint_id_bytes: &[u8; 32],
    token_bytes: &[u8; 16],
    v4_addrs: &[SocketAddrV4],
    v6_addrs: &[SocketAddrV6],
    relay_url: Option<&str>,
) -> Result<String, String> {
    let v4_slice = &v4_addrs[..v4_addrs.len().min(15)];
    let v6_slice = &v6_addrs[..v6_addrs.len().min(7)];
    let relay_compact = relay_url
        .map(compact_relay_url)
        .filter(|s| !s.is_empty());
    let has_relay = relay_compact.is_some();

    let relay_bytes = relay_compact.as_deref().map(str::as_bytes).unwrap_or(&[]);
    if relay_bytes.len() > u8::MAX as usize {
        return Err("中继地址过长，无法编码配对码".to_string());
    }

    let capacity = 1 + 32 + 16 + 1 + v4_slice.len() * 6 + v6_slice.len() * 18 + if has_relay { 1 + relay_bytes.len() } else { 0 };
    let mut buf = Vec::with_capacity(capacity);
    buf.push(PAIRING_TICKET_VERSION);
    buf.extend_from_slice(endpoint_id_bytes);
    buf.extend_from_slice(token_bytes);

    let flags: u8 = (v4_slice.len() as u8 & 0x0f)
        | ((v6_slice.len() as u8 & 0x07) << 4)
        | if has_relay { 0x80 } else { 0x00 };
    buf.push(flags);

    for v4 in v4_slice {
        buf.extend_from_slice(&v4.ip().octets());
        buf.extend_from_slice(&v4.port().to_be_bytes());
    }
    for v6 in v6_slice {
        buf.extend_from_slice(&v6.ip().octets());
        buf.extend_from_slice(&v6.port().to_be_bytes());
    }
    if has_relay {
        buf.push(relay_bytes.len() as u8);
        buf.extend_from_slice(relay_bytes);
    }

    Ok(format!("{PAIRING_TICKET_PREFIX}{}", base64url_encode(&buf)))
}

fn decode_pairing_ticket(ticket_str: &str) -> Result<PairingTicketPayload, String> {
    const HEADER_LEN: usize = 1 + 32 + 16 + 1;
    let trimmed = ticket_str.trim();
    let encoded = trimmed
        .strip_prefix(PAIRING_TICKET_PREFIX)
        .ok_or_else(|| "配对码格式无效，应以 sevo-peer:// 开头".to_string())?;
    let bytes = base64url_decode(encoded)?;

    if bytes.len() < HEADER_LEN {
        return Err("配对码长度不足或已截断".to_string());
    }
    if bytes[0] != PAIRING_TICKET_VERSION {
        return Err("配对码版本不受支持，请在双端重新生成最新配对码".to_string());
    }

    let endpoint_id_bytes: [u8; 32] = bytes[1..33]
        .try_into()
        .map_err(|_| "配对码节点标识损坏".to_string())?;
    let endpoint_id = EndpointId::from_bytes(&endpoint_id_bytes)
        .map_err(|e| format!("配对码节点公钥无效: {e}"))?
        .to_string();
    let token = encode_hex(&bytes[33..49]);

    let flags = bytes[49];
    let v4_count = (flags & 0x0f) as usize;
    let v6_count = ((flags >> 4) & 0x07) as usize;
    let has_relay = (flags & 0x80) != 0;

    let mut cursor = HEADER_LEN;
    let mut ip_addrs = Vec::with_capacity(v4_count + v6_count);

    for _ in 0..v4_count {
        if cursor + 6 > bytes.len() {
            return Err("配对码 IPv4 地址段损坏".to_string());
        }
        let ip = Ipv4Addr::new(
            bytes[cursor],
            bytes[cursor + 1],
            bytes[cursor + 2],
            bytes[cursor + 3],
        );
        let port = u16::from_be_bytes([bytes[cursor + 4], bytes[cursor + 5]]);
        ip_addrs.push(SocketAddr::V4(SocketAddrV4::new(ip, port)).to_string());
        cursor += 6;
    }

    for _ in 0..v6_count {
        if cursor + 18 > bytes.len() {
            return Err("配对码 IPv6 地址段损坏".to_string());
        }
        let octets: [u8; 16] = bytes[cursor..cursor + 16]
            .try_into()
            .map_err(|_| "配对码 IPv6 字节损坏".to_string())?;
        let port = u16::from_be_bytes([bytes[cursor + 16], bytes[cursor + 17]]);
        ip_addrs.push(SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::from(octets), port, 0, 0)).to_string());
        cursor += 18;
    }

    let relay_url = if has_relay {
        if cursor >= bytes.len() {
            return Err("配对码中继段长度缺失".to_string());
        }
        let len = bytes[cursor] as usize;
        cursor += 1;
        if cursor + len > bytes.len() {
            return Err("配对码中继段已截断".to_string());
        }
        let raw = std::str::from_utf8(&bytes[cursor..cursor + len])
            .map_err(|_| "配对码中继地址不是有效 UTF-8".to_string())?;
        cursor += len;
        let expanded = expand_relay_url(raw);
        if expanded.is_empty() {
            None
        } else {
            Some(expanded)
        }
    } else {
        None
    };

    if cursor != bytes.len() {
        return Err("配对码存在多余尾字节，请确认粘贴完整".to_string());
    }

    Ok(PairingTicketPayload {
        endpoint_id,
        token,
        ip_addrs,
        relay_url,
    })
}

fn truncate_status(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Pure-Rust URL-safe Base64 encoding (RFC 4648 §5, no padding).
fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i] as u32;
        let b1 = if i + 1 < input.len() {
            input[i + 1] as u32
        } else {
            0
        };
        let b2 = if i + 2 < input.len() {
            input[i + 2] as u32
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if i + 1 < input.len() {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        }
        i += 3;
    }
    out
}

/// Pure-Rust URL-safe Base64 decoding (tolerates optional `=` padding).
fn base64url_decode(input: &str) -> Result<Vec<u8>, String> {
    let clean = input.trim().trim_end_matches('=');
    let mut vals = Vec::with_capacity(clean.len());
    for b in clean.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return Err("配对码包含无效的 Base64 字符".to_string()),
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return Err("配对码长度不合法".to_string());
    }

    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i < vals.len() {
        let v0 = vals[i] as u32;
        let v1 = vals[i + 1] as u32;
        out.push(((v0 << 2) | (v1 >> 4)) as u8);
        if i + 2 < vals.len() {
            let v2 = vals[i + 2] as u32;
            out.push((((v1 & 0x0f) << 4) | (v2 >> 2)) as u8);
            if i + 3 < vals.len() {
                let v3 = vals[i + 3] as u32;
                out.push((((v2 & 0x03) << 6) | v3) as u8);
            }
        }
        i += 4;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static P2P_TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(name: &str) -> Self {
            let id = P2P_TEST_SEQ.fetch_add(1, Ordering::SeqCst);
            let p = std::env::temp_dir().join(format!(
                "sevo-p2p-test-{name}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_test_node(dir: &std::path::Path, device_name: &str) -> (Arc<StdMutex<SevoStore>>, P2pManager) {
        let store = SevoStore::open_with_skills_dir(dir.to_path_buf(), dir.join("generated_skills"))
            .expect("open isolated store");
        store
            .update_p2p_config(true, true, device_name)
            .expect("set device name");
        let shared = Arc::new(StdMutex::new(store));
        let mgr = P2pManager::new(shared.clone());
        (shared, mgr)
    }

    #[test]
    fn test_base64url_roundtrip() {
        for sample in [
            b"".as_slice(),
            b"a",
            b"ab",
            b"abc",
            b"sevo-peer-payload-{\"v\":1,\"ok\":true}",
        ] {
            let enc = base64url_encode(sample);
            let dec = base64url_decode(&enc).unwrap();
            assert_eq!(dec, sample);
        }
    }

    #[test]
    fn test_select_ticket_addrs_priority_filtering_and_loopback_fallback() {
        let default_v4 = Some(Ipv4Addr::new(192, 168, 31, 88));
        let raw: Vec<SocketAddr> = vec![
            "127.0.0.1:40000".parse().unwrap(),
            "169.254.12.34:40000".parse().unwrap(),
            "198.18.0.1:40000".parse().unwrap(),
            "[fe80::1]:40000".parse().unwrap(),
            "172.17.0.1:40000".parse().unwrap(),
            "100.64.0.12:40000".parse().unwrap(),
            "10.0.0.5:40000".parse().unwrap(),
            "192.168.31.88:40000".parse().unwrap(),
            "[fd00::1234]:40000".parse().unwrap(),
            "[2408:8207:1900::1]:40000".parse().unwrap(),
        ];

        // Default relay mode: max 2 IPv4 (P0 default route first, then P1 LAN), max 1 global IPv6 (skip ULA)
        let (v4_default, v6_default) = select_ticket_addrs(&raw, false, default_v4);
        assert_eq!(
            v4_default,
            vec![
                "192.168.31.88:40000".parse().unwrap(),
                "10.0.0.5:40000".parse().unwrap(),
            ]
        );
        assert_eq!(
            v6_default,
            vec!["[2408:8207:1900::1]:40000".parse().unwrap()]
        );

        // LAN-only mode: max 4 IPv4 (P0 -> P1 -> P2 Tailscale -> P3 Docker), noise dropped
        let (v4_lan, v6_lan) = select_ticket_addrs(&raw, true, default_v4);
        assert_eq!(
            v4_lan,
            vec![
                "192.168.31.88:40000".parse().unwrap(),
                "10.0.0.5:40000".parse().unwrap(),
                "100.64.0.12:40000".parse().unwrap(),
                "172.17.0.1:40000".parse().unwrap(),
            ]
        );
        assert_eq!(v6_lan.len(), 1);

        // Loopback-only environment must preserve loopback fallback
        let only_lb: Vec<SocketAddr> = vec!["127.0.0.1:54321".parse().unwrap()];
        let (v4_lb, v6_lb) = select_ticket_addrs(&only_lb, true, None);
        assert_eq!(v4_lb, vec!["127.0.0.1:54321".parse().unwrap()]);
        assert!(v6_lb.is_empty());
    }

    #[test]
    fn test_pairing_ticket_compact_roundtrip() {
        let secret = SecretKey::generate();
        let endpoint_id = secret.public();
        let token_bytes = [0xab_u8; 16];
        let v4 = vec!["192.168.31.88:51820".parse().unwrap()];
        let v6 = vec![];
        let relay = Some("https://aps1-1.relay.n0.iroh-canary.iroh.link./");

        let ticket =
            encode_pairing_ticket(endpoint_id.as_bytes(), &token_bytes, &v4, &v6, relay)
                .expect("encode compact ticket");
        assert!(ticket.starts_with(PAIRING_TICKET_PREFIX));
        assert!(
            ticket.len() < 160,
            "compact ticket unexpectedly long: {} ({})",
            ticket.len(),
            ticket
        );

        let decoded = decode_pairing_ticket(&ticket).expect("decode compact ticket");
        assert_eq!(decoded.endpoint_id, endpoint_id.to_string());
        assert_eq!(decoded.token, encode_hex(&token_bytes));
        assert_eq!(decoded.ip_addrs, vec!["192.168.31.88:51820".to_string()]);
        assert_eq!(
            decoded.relay_url.as_deref(),
            Some("https://aps1-1.relay.n0.iroh-canary.iroh.link./")
        );

        // LAN-only (2 IPv4, no relay) should stay under 105 chars
        let lan_ticket = encode_pairing_ticket(
            endpoint_id.as_bytes(),
            &token_bytes,
            &[
                "192.168.31.88:51820".parse().unwrap(),
                "10.0.0.5:51820".parse().unwrap(),
            ],
            &[],
            None,
        )
        .expect("encode lan ticket");
        assert!(
            lan_ticket.len() < 105,
            "lan ticket unexpectedly long: {}",
            lan_ticket.len()
        );
        let decoded_lan = decode_pairing_ticket(&lan_ticket).expect("decode lan ticket");
        assert_eq!(decoded_lan.relay_url, None);
        assert_eq!(decoded_lan.ip_addrs.len(), 2);

        // Legacy JSON or wrong-version payloads should be rejected cleanly
        let legacy_json = format!(
            "{PAIRING_TICKET_PREFIX}{}",
            base64url_encode(br#"{"v":1,"endpointId":"abc"}"#)
        );
        assert!(decode_pairing_ticket(&legacy_json).is_err());
    }

    /// 测试 1：配对 + 个人双向同步
    /// Node A 生成 personal 配对码 -> Node B 配对 -> 验证双方 trusted_peers 互信入库，
    /// 且 Node A 的个人笔记、置顶/适用场景、整理习惯完整同步落盘到 Node B，
    /// 同时绝不同步 project_mappings，并自动更新 Node B 的 Skills 索引。
    #[tokio::test]
    async fn test_pairing_and_personal_bidirectional_sync() {
        let dir_a = TempDirGuard::new("personal-a");
        let dir_b = TempDirGuard::new("personal-b");
        let (store_a, mgr_a) = make_test_node(&dir_a.0, "Workstation-A");
        let (store_b, mgr_b) = make_test_node(&dir_b.0, "Laptop-B");

        // Prepare Node A data: personal note with pin & trigger_hint, personal habit, and local repo mapping
        let note_a = {
            let s = store_a.lock().unwrap();
            let created = s
                .create_note(
                    "SevoCore",
                    "日志排障清单",
                    "# 日志排障清单\n\n- 优先核对客户端心跳超时字段\n",
                )
                .unwrap();
            s.toggle_note_pin(&created.id, true).unwrap();
            s.update_note_trigger(&created.id, "排查连接超时或重连失败时阅读")
                .unwrap();
            s.add_habit("结论直接给出字段名和命令").unwrap();
            s.add_project_path("SevoCore", "E:/machine-a-only/sevo-repo")
                .unwrap();
            s.read_note(&created.id).unwrap()
        };

        // Also prepare a unique personal note on Node B to verify bidirectional sync back to Node A
        {
            let s = store_b.lock().unwrap();
            s.create_note(
                "SevoCore",
                "本地快捷键备忘",
                "# 本地快捷键备忘\n\n- Ctrl+K 打开快速检索\n",
            )
            .unwrap();
        }

        mgr_a.start_loopback_for_test().await.unwrap();
        mgr_b.start_loopback_for_test().await.unwrap();

        let state_a = mgr_a.get_p2p_state().await.unwrap();
        let state_b = mgr_b.get_p2p_state().await.unwrap();
        assert!(state_a.running && state_b.running);

        // Node A creates one-time personal pairing ticket -> Node B accepts
        let ticket_info = mgr_a
            .create_pairing_ticket("personal".to_string(), None, None, None)
            .await
            .unwrap();
        assert!(ticket_info.ticket.starts_with("sevo-peer://"));
        assert_eq!(ticket_info.role, "personal");

        let sync_res = mgr_b
            .accept_pairing_ticket(ticket_info.ticket.clone())
            .await
            .unwrap();
        assert!(sync_res.ok, "initial sync failed: {}", sync_res.message);
        assert_eq!(sync_res.pulled_notes, 1);
        assert_eq!(sync_res.pushed_notes, 1);

        // One-time token cannot be reused
        let replay_err = mgr_b.accept_pairing_ticket(ticket_info.ticket).await;
        assert!(replay_err.is_err(), "replayed pairing token must be rejected");

        // Verify both trusted_peers tables recorded mutual trust
        {
            let sa = store_a.lock().unwrap();
            let peer_b = sa.get_trusted_peer(&state_b.endpoint_id).unwrap().unwrap();
            assert_eq!(peer_b.role, "personal");
            assert_eq!(peer_b.device_name, "Laptop-B");
        }
        {
            let sb = store_b.lock().unwrap();
            let peer_a = sb.get_trusted_peer(&state_a.endpoint_id).unwrap().unwrap();
            assert_eq!(peer_a.role, "personal");
            assert_eq!(peer_a.device_name, "Workstation-A");

            // Verify Node A's note synced to Node B's SQLite AND disk with pinned + trigger_hint
            let notes_b = sb.search_notes(None, Some("personal"), Some("SevoCore")).unwrap();
            assert_eq!(notes_b.len(), 2);
            let synced_note = notes_b
                .iter()
                .find(|n| n.slug == note_a.slug)
                .expect("Node A note should exist on Node B");
            assert!(synced_note.pinned, "pinned flag must sync");
            assert_eq!(synced_note.trigger_hint, "排查连接超时或重连失败时阅读");
            let disk_content = fs::read_to_string(&synced_note.file_path).unwrap();
            assert!(disk_content.contains("优先核对客户端心跳超时字段"));
            assert!(
                synced_note.file_path.contains(&dir_b.0.to_string_lossy().to_string()),
                "synced note must land in Node B's own data_dir"
            );

            // Verify habit synced
            let habits_b = sb.list_habits().unwrap();
            assert!(
                habits_b.iter().any(|h| h.rule_text == "结论直接给出字段名和命令"),
                "personal habit must sync to Node B"
            );

            // Verify project_mappings were NOT synced
            let mappings_b = sb.list_project_mapping_records().unwrap();
            assert!(
                mappings_b.is_empty(),
                "local machine project_mappings must never sync"
            );

            // Verify skills auto-synced on Node B
            let skill_state_b = sb.get_skill_sync_state().unwrap();
            assert_eq!(skill_state_b.synced_count, 1);
        }

        // Verify Node B's note also synced back to Node A
        {
            let sa = store_a.lock().unwrap();
            let notes_a = sa.search_notes(None, Some("personal"), Some("SevoCore")).unwrap();
            assert_eq!(notes_a.len(), 2);
            assert!(notes_a.iter().any(|n| n.title == "本地快捷键备忘"));
        }

        // Verify linear fast-forward: Node A edits note_a -> sync -> Node B fast-forwards cleanly
        {
            let sa = store_a.lock().unwrap();
            sa.save_note(
                &note_a.id,
                &note_a.title,
                "# 日志排障清单\n\n- 优先核对客户端心跳超时字段\n- 补充：检查本地代理配置\n",
                Some("补充代理排查"),
            )
            .unwrap();
        }
        let ff_res = mgr_b.sync_peer(state_a.endpoint_id.clone()).await.unwrap();
        assert!(ff_res.ok);
        assert_eq!(ff_res.pulled_notes, 1);
        assert_eq!(ff_res.conflict_proposals, 0);
        {
            let sb = store_b.lock().unwrap();
            let updated_b = sb.read_note(&note_a.id).unwrap();
            assert!(updated_b.content.contains("检查本地代理配置"));
            assert!(sb.list_proposals().unwrap().is_empty());
        }

        mgr_b.stop_runtime().await;
        mgr_a.stop_runtime().await;
    }

    /// 测试 2：并发修改分叉保护
    /// Node A 与 Node B 各自独立修改同一篇个人笔记后触发同步 ->
    /// 验证双方均未丢失本地修改，且自动生成待确认合并提案（重复同步不重复建提案）。
    #[tokio::test]
    async fn test_concurrent_edit_divergence_creates_merge_proposal() {
        let dir_a = TempDirGuard::new("conflict-a");
        let dir_b = TempDirGuard::new("conflict-b");
        let (store_a, mgr_a) = make_test_node(&dir_a.0, "Desktop-A");
        let (store_b, mgr_b) = make_test_node(&dir_b.0, "Laptop-B");

        let note = {
            let sa = store_a.lock().unwrap();
            sa.create_note(
                "BackendAPI",
                "缓存失效策略",
                "# 缓存失效策略\n\n- 初始基线内容 v1\n",
            )
            .unwrap()
        };

        mgr_a.start_loopback_for_test().await.unwrap();
        mgr_b.start_loopback_for_test().await.unwrap();
        let state_a = mgr_a.get_p2p_state().await.unwrap();

        // Pair and sync baseline v1
        let ticket = mgr_a
            .create_pairing_ticket("personal".to_string(), None, None, None)
            .await
            .unwrap();
        let init_sync = mgr_b.accept_pairing_ticket(ticket.ticket).await.unwrap();
        assert!(init_sync.ok);

        // Both nodes independently edit the same note from v1
        let content_a_v2 = "# 缓存失效策略\n\n- Node A 修改：写库后延迟双删 300ms\n";
        let content_b_v2 = "# 缓存失效策略\n\n- Node B 修改：改用版本号前缀失效\n";
        {
            let sa = store_a.lock().unwrap();
            sa.save_note(&note.id, &note.title, content_a_v2, Some("A 独立修改"))
                .unwrap();
        }
        {
            let sb = store_b.lock().unwrap();
            sb.save_note(&note.id, &note.title, content_b_v2, Some("B 独立修改"))
                .unwrap();
        }

        // Sync triggers divergence protection on both sides
        let conflict_res = mgr_b.sync_peer(state_a.endpoint_id.clone()).await.unwrap();
        assert!(conflict_res.ok);
        assert_eq!(conflict_res.conflict_proposals, 1);

        // Verify Node B kept its own local file & created a pending merge proposal with Node A's text
        {
            let sb = store_b.lock().unwrap();
            let b_note = sb.read_note(&note.id).unwrap();
            assert_eq!(b_note.content, content_b_v2, "Node B local edit must NOT be overwritten");
            let b_disk = fs::read_to_string(&b_note.file_path).unwrap();
            assert_eq!(b_disk, content_b_v2);

            let proposals_b = sb.list_proposals().unwrap();
            assert_eq!(proposals_b.len(), 1);
            assert_eq!(proposals_b[0].status, "pending");
            assert_eq!(proposals_b[0].target_note_id, note.id);
            assert_eq!(proposals_b[0].after_text, content_a_v2);
            assert!(proposals_b[0].source_context.contains("Desktop-A"));
        }

        // Verify Node A also kept its own local file & created a pending merge proposal with Node B's text
        {
            let sa = store_a.lock().unwrap();
            let a_note = sa.read_note(&note.id).unwrap();
            assert_eq!(a_note.content, content_a_v2, "Node A local edit must NOT be overwritten");

            let proposals_a = sa.list_proposals().unwrap();
            assert_eq!(proposals_a.len(), 1);
            assert_eq!(proposals_a[0].status, "pending");
            assert_eq!(proposals_a[0].after_text, content_b_v2);
            assert!(proposals_a[0].source_context.contains("Laptop-B"));
        }

        // Re-syncing must NOT create duplicate pending proposals
        let repeat_res = mgr_b.sync_peer(state_a.endpoint_id).await.unwrap();
        assert!(repeat_res.ok);
        assert_eq!(repeat_res.conflict_proposals, 0);
        assert_eq!(store_b.lock().unwrap().list_proposals().unwrap().len(), 1);
        assert_eq!(store_a.lock().unwrap().list_proposals().unwrap().len(), 1);

        mgr_b.stop_runtime().await;
        mgr_a.stop_runtime().await;
    }

    /// 测试 3：多项目多团队隔离 + 个人权限硬隔离
    /// Node A 同时维护两个共享项目（SharedAPI 与 OtherTeamSecret）和 1 篇个人私密笔记，
    /// 仅邀请 Node C 加入「SharedAPI」协作（review 模式，协作者角色）->
    /// 验证 Node C 既拿不到 A 的个人笔记，也拿不到未授权的 OtherTeamSecret 项目笔记，
    /// 同时能正常拉取 SharedAPI 共享笔记并向 A 投递 SharedAPI 分享稿。
    #[tokio::test]
    async fn test_team_role_hard_isolation_and_team_sync() {
        let dir_a = TempDirGuard::new("team-host-a");
        let dir_c = TempDirGuard::new("team-member-c");
        let (store_a, mgr_a) = make_test_node(&dir_a.0, "Maintainer-A");
        let (store_c, mgr_c) = make_test_node(&dir_c.0, "Member-C");

        // Node A: configure two distinct project spaces, 1 private personal note, and published notes in both projects
        {
            let sa = store_a.lock().unwrap();
            sa.upsert_project_space("SharedAPI", "review", "maintainer")
                .unwrap();
            sa.upsert_project_space("OtherTeamSecret", "review", "maintainer")
                .unwrap();
            sa.create_note(
                "PrivateSecret",
                "个人私密排障草稿",
                "# 个人私密排障草稿\n\n- 仅限本人查看，绝不能泄露给协作节点\n",
            )
            .unwrap();
            let pub_src = sa
                .create_note(
                    "SharedAPI",
                    "接口鉴权规范",
                    "# 接口鉴权规范\n\n- 所有请求统一携带 X-Request-Id\n",
                )
                .unwrap();
            sa.promote_to_team(&pub_src.id, Some("发布 SharedAPI 鉴权规范"))
                .unwrap();
            let other_src = sa
                .create_note(
                    "OtherTeamSecret",
                    "财务结算内部口径",
                    "# 财务结算内部口径\n\n- 仅限另一个团队项目可见\n",
                )
                .unwrap();
            sa.promote_to_team(&other_src.id, Some("发布另一团队内部规范"))
                .unwrap();
            let pub_res = sa.publish_team_release(None).unwrap();
            assert_eq!(pub_res.released_count, 2);
        }

        // Node C: create a personal note under SharedAPI and queue it for submission
        {
            let sc = store_c.lock().unwrap();
            let member_note = sc
                .create_note(
                    "SharedAPI",
                    "限流重试建议",
                    "# 限流重试建议\n\n- 遇到 HTTP 429 使用指数退避重试\n",
                )
                .unwrap();
            sc.promote_to_team(&member_note.id, Some("成员投稿限流经验"))
                .unwrap();
        }

        mgr_a.start_loopback_for_test().await.unwrap();
        mgr_c.start_loopback_for_test().await.unwrap();
        let state_a = mgr_a.get_p2p_state().await.unwrap();

        // Node A issues a project-scoped `team` ticket ONLY for `SharedAPI`
        let team_ticket = mgr_a
            .create_pairing_ticket(
                "team".to_string(),
                Some(vec!["SharedAPI".to_string()]),
                Some("review".to_string()),
                Some("member".to_string()),
            )
            .await
            .unwrap();
        assert_eq!(team_ticket.role, "team");
        assert_eq!(team_ticket.projects, vec!["SharedAPI".to_string()]);

        let sync_res = mgr_c.accept_pairing_ticket(team_ticket.ticket).await.unwrap();
        assert!(sync_res.ok, "project sync should succeed: {}", sync_res.message);
        assert_eq!(sync_res.role, "team");
        assert_eq!(
            sync_res.pulled_notes, 1,
            "Node C should pull ONLY SharedAPI note (not OtherTeamSecret)"
        );
        assert_eq!(
            sync_res.delivered_inbox_items, 1,
            "Node C should deliver its queued SharedAPI inbox item to maintainer A"
        );

        // Verify Node C received ONLY SharedAPI team note, ZERO OtherTeamSecret notes, and ZERO personal notes
        {
            let sc = store_c.lock().unwrap();
            let team_notes_c = sc.search_notes(None, Some("team"), None).unwrap();
            assert_eq!(team_notes_c.len(), 1);
            assert_eq!(team_notes_c[0].project, "SharedAPI");
            assert_eq!(team_notes_c[0].title, "接口鉴权规范");
            let disk_team = fs::read_to_string(&team_notes_c[0].file_path).unwrap();
            assert!(disk_team.contains("X-Request-Id"));
            assert!(team_notes_c[0].file_path.contains("team"));

            assert!(
                !team_notes_c.iter().any(|n| n.project == "OtherTeamSecret"),
                "Unauthorized project OtherTeamSecret must never leak to Node C"
            );

            let personal_notes_c = sc.search_notes(None, Some("personal"), None).unwrap();
            assert!(
                !personal_notes_c.iter().any(|n| n.title == "个人私密排障草稿"),
                "Node A's private personal note must never leak to Node C"
            );

            // Delivered draft is no longer queued locally on Node C
            assert!(sc
                .list_queued_team_inbox_for_projects(&["SharedAPI".to_string()])
                .unwrap()
                .is_empty());

            // Node C's project space should be initialized as member for SharedAPI
            let state_c = sc.get_team_state().unwrap();
            let sp = state_c
                .spaces
                .iter()
                .find(|s| s.project == "SharedAPI")
                .expect("SharedAPI space created on Node C");
            assert_eq!(sp.mode, "review");
            assert_eq!(sp.local_role, "member");
        }

        // Verify Node A's inbox received Node C's SharedAPI contribution
        {
            let sa = store_a.lock().unwrap();
            let team_state_a = sa.get_team_state().unwrap();
            assert_eq!(team_state_a.inbox.len(), 1);
            assert_eq!(team_state_a.inbox[0].project, "SharedAPI");
            assert_eq!(team_state_a.inbox[0].title, "限流重试建议");
            assert_eq!(team_state_a.inbox[0].author, "Member-C");
        }

        // Hard isolation test: Node C tries to dial Node A on `sevo/personal/1` -> MUST BE REJECTED!
        let personal_attempt = mgr_c.attempt_raw_personal_sync(&state_a.endpoint_id).await;
        assert!(
            personal_attempt.is_err(),
            "collaborator peer MUST be rejected on sevo/personal/1, got: {:?}",
            personal_attempt
        );

        mgr_c.stop_runtime().await;
        mgr_a.stop_runtime().await;
    }
}
