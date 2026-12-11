//! 广播策略：控制流与数据流（设计文档 6.8 / 12.8）。

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use yanshi_core::{Atom, AtomKind, Bbox, Seq, SessionId};
use yanshi_render::thumb::ThumbKind;
use yanshi_render::tile::TileKey;

/// 订阅者标识。
pub type SubscriberId = u64;

/// 单个订阅者队列的**数据流**上限（事件数）。
pub const QUEUE_DATA_LIMIT: usize = 256;

/// 单个订阅者队列的**硬上限**（事件数）。
pub const QUEUE_HARD_LIMIT: usize = 1024;

fn is_data_event(event: &BroadcastEvent) -> bool {
    matches!(
        event,
        BroadcastEvent::Tiles { .. } | BroadcastEvent::Thumbnail { .. }
    )
}

/// 推送通道类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushChannel {
    /// WebSocket：接收控制流与视口内的数据流。
    WebSocket,
    /// MCP stdio：不接收推送，改为轮询（`get_log` / `get_render_status`）。
    Poll,
    /// 进程内订阅（测试与嵌入式）。
    InProcess,
}

impl PushChannel {
    /// 是否接收推送。
    pub const fn accepts_push(self) -> bool {
        !matches!(self, Self::Poll)
    }
}

/// 订阅者。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Subscriber {
    /// 标识。
    pub id: SubscriberId,
    /// 会话。
    pub session: SessionId,
    /// 通道。
    pub channel: PushChannel,
    /// 视口（文档坐标），仅影响数据流。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Bbox>,
    /// 缩放级别。
    #[serde(default = "default_zoom")]
    pub zoom: f64,
}

fn default_zoom() -> f64 {
    1.0
}

impl Broadcaster {
    /// **★ 所有订阅者视口的**并集**（视口淘汰要用 ✓，2026-10-15 ✓）★**
    pub fn viewport_union(&self) -> Option<Bbox> {
        let mut union: Option<Bbox> = None;
        for subscriber in self.subscribers.values() {
            let viewport = subscriber.viewport?;
            union = Some(match union {
                Some(current) => current.union(&viewport),
                None => viewport,
            });
        }
        union
    }
}

/// 广播事件。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BroadcastEvent {
    /// 控制流：原子元数据（大二进制已外置至 CAS，原子本体体积可忽略）。
    Atom {
        /// 原子 id。
        atom_id: String,
        /// 权威序号。
        seq: Seq,
        /// 原子类型。
        kind: AtomKind,
        /// 操作者。
        actor: String,
        /// 会话。
        session: SessionId,
        /// 是否重型原子（触发快照）。
        heavy: bool,
        /// 完整原子（客户端本地折叠用；blob 已外置）。
        atom: Box<Atom>,
    },
    /// 数据流：tile 更新（已按视口过滤）。
    Tiles {
        /// tile 边长。
        tile_size: u32,
        /// 失效/更新过的 tile。
        keys: Vec<TileKey>,
    },
    /// 数据流：缩略图更新。
    Thumbnail {
        /// 缩略图类型。
        kind: ThumbKind,
    },
    /// job 完成事件（只服务 Web 客户端）。
    JobFinished {
        /// job id。
        job_id: String,
        /// 终态。
        status: String,
    },
    /// 标注通道有新内容（Web 客户端提示）。
    Annotation {
        /// 待处理标注数。
        pending: usize,
    },
    /// 协作在线感知与光标广播（FG-09：join / leave / cursor）。
    Presence {
        /// 操作者标识。
        actor: String,
        /// 在线动作。
        action: PresenceAction,
        /// 文档坐标光标（仅 cursor 或可选附带）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<[f64; 2]>,
    },
}

/// 在线感知动作（FG-09）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceAction {
    /// 加入文档协作会话。
    Join,
    /// 离开文档协作会话。
    Leave,
    /// 光标位置更新。
    Cursor,
}

/// 一次投递。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    /// 接收者。
    pub subscriber: SubscriberId,
    /// 事件。
    pub event: BroadcastEvent,
}

/// 广播统计（设计文档 14.9）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BroadcastStats {
    /// 控制流事件数。
    pub control_events: u64,
    /// 控制流投递次数。
    pub control_deliveries: u64,
    /// 数据流事件数。
    pub data_events: u64,
    /// 数据流投递次数（已通过视口过滤）。
    pub data_deliveries: u64,
    /// 被视口过滤掉的 tile 投递次数。
    pub data_filtered: u64,
    /// 因通道不支持推送而改走轮询的次数。
    pub polled_instead: u64,
    /// 队列越过数据流上限后被丢弃的数据流事件数（控制流不受影响）。
    pub queue_dropped_data: u64,
    /// 队列越过硬上限后被丢弃的事件数（此后该连接会被断开）。
    pub queue_dropped_overflow: u64,
}

/// 广播器。
#[derive(Debug, Default)]
pub struct Broadcaster {
    subscribers: BTreeMap<SubscriberId, Subscriber>,
    queues: BTreeMap<SubscriberId, Vec<BroadcastEvent>>,
    overflowed: BTreeSet<SubscriberId>,
    next_id: SubscriberId,
    stats: BroadcastStats,
}

impl Broadcaster {
    /// 空广播器。
    pub fn new() -> Self {
        Self {
            next_id: 1,
            ..Self::default()
        }
    }

    /// 订阅。
    pub fn subscribe(
        &mut self,
        session: impl Into<SessionId>,
        channel: PushChannel,
    ) -> SubscriberId {
        let id = self.next_id;
        self.next_id += 1;
        self.subscribers.insert(
            id,
            Subscriber {
                id,
                session: session.into(),
                channel,
                viewport: None,
                zoom: 1.0,
            },
        );
        self.queues.insert(id, Vec::new());
        id
    }

    /// 退订。
    pub fn unsubscribe(&mut self, id: SubscriberId) -> bool {
        self.queues.remove(&id);
        self.overflowed.remove(&id);
        self.subscribers.remove(&id).is_some()
    }

    /// 订阅者数。
    pub fn len(&self) -> usize {
        self.subscribers.len()
    }

    /// 是否没有订阅者。
    pub fn is_empty(&self) -> bool {
        self.subscribers.is_empty()
    }

    /// 设置视口（WS 的 viewport/zoom 订阅消息）。
    pub fn set_viewport(&mut self, id: SubscriberId, viewport: Option<Bbox>, zoom: f64) -> bool {
        match self.subscribers.get_mut(&id) {
            Some(subscriber) => {
                subscriber.viewport = viewport;
                subscriber.zoom = zoom;
                true
            }
            None => false,
        }
    }

    /// 查询订阅者。
    pub fn subscriber(&self, id: SubscriberId) -> Option<&Subscriber> {
        self.subscribers.get(&id)
    }

    /// 统计。
    pub const fn stats(&self) -> BroadcastStats {
        self.stats
    }

    /// 控制流：把原子元数据广播给所有接收推送的订阅者。
    pub fn publish_atom(&mut self, atom: &Atom) -> Vec<Delivery> {
        let event = BroadcastEvent::Atom {
            atom_id: atom.id.clone(),
            seq: atom.seq,
            kind: atom.kind,
            actor: atom.actor.clone(),
            session: atom.session.clone(),
            heavy: atom.is_heavy(),
            atom: Box::new(atom.clone()),
        };
        self.stats.control_events += 1;
        let deliveries = self.deliver(event.clone());
        self.stats.control_deliveries += deliveries.len() as u64;
        let polling = self
            .subscribers
            .values()
            .filter(|subscriber| !subscriber.channel.accepts_push())
            .count() as u64;
        self.stats.polled_instead += polling;
        deliveries
    }

    /// 数据流：tile 更新，仅推给视口相交的接收推送的订阅者。
    pub fn publish_tiles(&mut self, tile_size: u32, keys: &[TileKey]) -> Vec<Delivery> {
        let event = BroadcastEvent::Tiles {
            tile_size,
            keys: keys.to_vec(),
        };
        self.stats.data_events += 1;
        let mut deliveries = Vec::new();
        let targets: Vec<SubscriberId> = self
            .subscribers
            .values()
            .filter(|subscriber| subscriber.channel.accepts_push())
            .map(|subscriber| subscriber.id)
            .collect();
        for id in targets {
            let visible: Vec<TileKey> = keys
                .iter()
                .copied()
                .filter(|key| {
                    let viewport = self
                        .subscribers
                        .get(&id)
                        .and_then(|subscriber| subscriber.viewport);
                    match viewport {
                        Some(viewport) => tile_bounds(tile_size, *key).intersects(&viewport),
                        None => true, // 未声明视口：按需全量（客户端自行缓存）
                    }
                })
                .collect();
            if visible.is_empty() {
                self.stats.data_filtered += keys.len() as u64;
                continue;
            }
            self.stats.data_filtered += (keys.len() - visible.len()) as u64;
            let filtered = if visible.len() == keys.len() {
                event.clone()
            } else {
                BroadcastEvent::Tiles {
                    tile_size,
                    keys: visible,
                }
            };
            if self.enqueue(id, filtered.clone()) {
                deliveries.push(Delivery {
                    subscriber: id,
                    event: filtered,
                });
            }
        }
        self.stats.data_deliveries += deliveries.len() as u64;
        deliveries
    }

    /// 数据流：缩略图更新。
    /// 协作在线感知与光标广播（FG-09）：推送给所有接受推送的订阅者。
    pub fn publish_presence(
        &mut self,
        actor: impl Into<String>,
        action: PresenceAction,
        cursor: Option<[f64; 2]>,
    ) -> Vec<Delivery> {
        let event = BroadcastEvent::Presence {
            actor: actor.into(),
            action,
            cursor,
        };
        self.stats.control_events += 1;
        let deliveries = self.deliver(event);
        self.stats.control_deliveries += deliveries.len() as u64;
        deliveries
    }

    /// 投递缩略图更新。
    pub fn publish_thumbnail(&mut self, kind: ThumbKind) -> Vec<Delivery> {
        self.stats.data_events += 1;
        let deliveries = self.deliver(BroadcastEvent::Thumbnail { kind });
        self.stats.data_deliveries += deliveries.len() as u64;
        deliveries
    }

    /// 事件：job 完成（只服务 Web 客户端）。
    pub fn publish_job_finished(
        &mut self,
        job_id: impl Into<String>,
        status: &str,
    ) -> Vec<Delivery> {
        self.deliver(BroadcastEvent::JobFinished {
            job_id: job_id.into(),
            status: status.to_owned(),
        })
    }

    /// 事件：标注通道有新内容。
    pub fn publish_annotations(&mut self, pending: usize) -> Vec<Delivery> {
        self.deliver(BroadcastEvent::Annotation { pending })
    }

    /// 取出某个订阅者排队的事件（WS 写出队列）。
    pub fn drain(&mut self, id: SubscriberId) -> Vec<BroadcastEvent> {
        self.queues
            .get_mut(&id)
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// 队列中待发送的事件数。
    pub fn queued(&self, id: SubscriberId) -> usize {
        self.queues.get(&id).map(|queue| queue.len()).unwrap_or(0)
    }

    /// 取出并清除「该订阅者已溢出」标记（推送线程据此断开连接）。
    pub fn take_overflowed(&mut self, id: SubscriberId) -> bool {
        self.overflowed.remove(&id)
    }

    /// 入队；返回是否真的排进去了（被上限丢掉的事件不计入投递）。
    fn enqueue(&mut self, id: SubscriberId, event: BroadcastEvent) -> bool {
        let Some(queue) = self.queues.get_mut(&id) else {
            return false;
        };
        if self.overflowed.contains(&id) {
            self.stats.queue_dropped_overflow += 1;
            return false;
        }
        if is_data_event(&event) {
            if queue.len() >= QUEUE_DATA_LIMIT {
                self.stats.queue_dropped_data += 1;
                return false;
            }
            queue.push(event);
            return true;
        }
        if queue.len() >= QUEUE_HARD_LIMIT {
            let oldest_data = queue.iter().position(is_data_event);
            match oldest_data {
                Some(position) => {
                    queue.remove(position);
                    self.stats.queue_dropped_data += 1;
                }
                None => {
                    self.overflowed.insert(id);
                    self.stats.queue_dropped_overflow += 1;
                    return false;
                }
            }
        }
        queue.push(event);
        true
    }

    fn deliver(&mut self, event: BroadcastEvent) -> Vec<Delivery> {
        let targets: Vec<SubscriberId> = self
            .subscribers
            .values()
            .filter(|subscriber| subscriber.channel.accepts_push())
            .map(|subscriber| subscriber.id)
            .collect();
        let mut deliveries = Vec::with_capacity(targets.len());
        for id in targets {
            if self.enqueue(id, event.clone()) {
                deliveries.push(Delivery {
                    subscriber: id,
                    event: event.clone(),
                });
            }
        }
        deliveries
    }
}

/// tile 在文档坐标下的边界（广播过滤用；与 `TileGrid::bounds` 同构）。
pub fn tile_bounds(tile_size: u32, key: TileKey) -> Bbox {
    Bbox::new(
        (key.x * tile_size) as f64,
        (key.y * tile_size) as f64,
        tile_size as f64,
        tile_size as f64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn atom(kind: AtomKind, seq: Seq, id: &str) -> Atom {
        let mut atom = Atom::new(kind, "human:1", "session:a", json!({})).with_id(id);
        atom.seq = seq;
        atom
    }

    /// **★ `viewport_union` 的**保守规则**（2026-10-15 ✓）★**
    #[test]
    fn viewport_union_is_conservative() {
        let mut broadcaster = Broadcaster::new();
        assert!(
            broadcaster.viewport_union().is_none(),
            "没有观看者 ⇒ 必须是 None ✓（不淘汰 ✓）"
        );
        let a = broadcaster.subscribe("session:a", PushChannel::WebSocket);
        broadcaster.set_viewport(a, Some(Bbox::new(0.0, 0.0, 10.0, 10.0)), 1.0);
        let one = broadcaster
            .viewport_union()
            .expect("有视口 ⇒ 应当是 Some ✓");
        assert!(
            one.x == 0.0 && one.y == 0.0 && one.w == 10.0 && one.h == 10.0,
            "单个观看者 ⇒ 并集就是它本身 ✓（实测 {one:?} ✗）"
        );
        let b = broadcaster.subscribe("session:b", PushChannel::WebSocket);
        broadcaster.set_viewport(b, Some(Bbox::new(20.0, 30.0, 10.0, 10.0)), 1.0);
        let both = broadcaster
            .viewport_union()
            .expect("都有视口 ⇒ 应当是 Some ✓");
        assert!(
            both.x <= 0.0 && both.y <= 0.0 && both.x + both.w >= 30.0 && both.y + both.h >= 40.0,
            "并集必须**同时覆盖**两块 ✓（实测 {both:?} ✗）"
        );
        let c = broadcaster.subscribe("session:c", PushChannel::WebSocket);
        assert!(
            broadcaster.viewport_union().is_none(),
            "**有人没声明视口 ⇒ 必须 None** ✓（那是「按需全量」✓ ⇒ 谁都不许淘汰 ✓）"
        );
        broadcaster.set_viewport(c, Some(Bbox::new(-5.0, -5.0, 1.0, 1.0)), 1.0);
        let again = broadcaster.viewport_union().expect("三人都声明 ⇒ Some ✓");
        assert!(
            again.x <= -5.0 && again.y <= -5.0 && again.x + again.w >= 30.0,
            "第三人加入后并集要**变大** ✓（实测 {again:?} ✗）"
        );
    }

    #[test]
    fn control_flow_reaches_every_pushing_subscriber_regardless_of_viewport() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("session:web", PushChannel::WebSocket);
        let other = broadcaster.subscribe("session:web2", PushChannel::WebSocket);
        broadcaster.set_viewport(web, Some(Bbox::new(0.0, 0.0, 10.0, 10.0)), 1.0);
        broadcaster.set_viewport(other, Some(Bbox::new(900.0, 900.0, 10.0, 10.0)), 1.0);

        let deliveries = broadcaster.publish_atom(&atom(AtomKind::CreateLayer, 1, "a1"));
        assert_eq!(deliveries.len(), 2, "创建类原子必须全局广播");
        for subscriber in [web, other] {
            let queued = broadcaster.drain(subscriber);
            assert_eq!(queued.len(), 1);
            match &queued[0] {
                BroadcastEvent::Atom { kind, seq, .. } => {
                    assert_eq!(*kind, AtomKind::CreateLayer);
                    assert_eq!(*seq, 1);
                }
                other => panic!("期望 Atom 事件，得到 {other:?}"),
            }
        }
        let stats = broadcaster.stats();
        assert_eq!(stats.control_events, 1);
        assert_eq!(stats.control_deliveries, 2);
    }

    #[test]
    fn poll_channels_receive_no_pushes() {
        let mut broadcaster = Broadcaster::new();
        let stdio = broadcaster.subscribe("session:mcp", PushChannel::Poll);
        let web = broadcaster.subscribe("session:web", PushChannel::WebSocket);

        broadcaster.publish_atom(&atom(AtomKind::DrawStroke, 2, "a2"));
        assert_eq!(broadcaster.queued(stdio), 0, "MCP stdio 不做推送");
        assert_eq!(broadcaster.queued(web), 1);
        assert_eq!(broadcaster.stats().polled_instead, 1);
    }

    #[test]
    fn data_flow_is_filtered_by_viewport() {
        let mut broadcaster = Broadcaster::new();
        let near = broadcaster.subscribe("session:a", PushChannel::WebSocket);
        let far = broadcaster.subscribe("session:b", PushChannel::WebSocket);
        let no_viewport = broadcaster.subscribe("session:c", PushChannel::WebSocket);
        broadcaster.set_viewport(near, Some(Bbox::new(0.0, 0.0, 512.0, 256.0)), 1.0);
        broadcaster.set_viewport(far, Some(Bbox::new(8192.0, 8192.0, 64.0, 64.0)), 1.0);

        let keys = vec![TileKey::new(0, 0), TileKey::new(1, 0), TileKey::new(64, 64)];
        let deliveries = broadcaster.publish_tiles(256, &keys);
        assert_eq!(deliveries.len(), 2);
        let near_events = broadcaster.drain(near);
        match &near_events[0] {
            BroadcastEvent::Tiles { keys, .. } => {
                assert_eq!(keys, &vec![TileKey::new(0, 0), TileKey::new(1, 0)]);
            }
            other => panic!("期望 Tiles，得到 {other:?}"),
        }
        assert!(broadcaster.drain(far).is_empty(), "视口外不推送数据流");
        assert_eq!(broadcaster.drain(no_viewport).len(), 1);
        let stats = broadcaster.stats();
        assert_eq!(stats.data_filtered, 4);
        assert_eq!(stats.data_deliveries, 2);
    }

    #[test]
    fn unsubscribe_stops_delivery() {
        let mut broadcaster = Broadcaster::new();
        let id = broadcaster.subscribe("s", PushChannel::WebSocket);
        assert!(broadcaster.unsubscribe(id));
        assert!(broadcaster
            .publish_atom(&atom(AtomKind::Comment, 3, "a3"))
            .is_empty());
        assert!(broadcaster.is_empty());
        assert!(!broadcaster.unsubscribe(id));
    }

    #[test]
    fn job_and_annotation_events_are_delivered() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("s", PushChannel::WebSocket);
        broadcaster.publish_job_finished("job_1", "committed");
        broadcaster.publish_annotations(2);
        broadcaster.publish_thumbnail(ThumbKind::Doc128);
        let events = broadcaster.drain(web);
        assert_eq!(events.len(), 3);
        assert!(matches!(events[0], BroadcastEvent::JobFinished { .. }));
        assert!(matches!(
            events[1],
            BroadcastEvent::Annotation { pending: 2 }
        ));
        assert!(matches!(events[2], BroadcastEvent::Thumbnail { .. }));
    }

    /// **慢客户端（审计 P1-3）**：数据流排队到上限就被丢，**控制流不丢**。
    #[test]
    fn queue_drops_data_flow_before_control_flow() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("s", PushChannel::WebSocket);
        let keys = vec![TileKey::new(0, 0)];
        let overshoot = 10;
        for _ in 0..QUEUE_DATA_LIMIT + overshoot {
            broadcaster.publish_tiles(256, &keys);
        }
        assert_eq!(
            broadcaster.queued(web),
            QUEUE_DATA_LIMIT,
            "数据流排队不得超过软上限"
        );
        assert_eq!(
            broadcaster.stats().queue_dropped_data,
            overshoot as u64,
            "超出的数据流事件必须被**计数**（不许静默丢）"
        );
        assert!(
            !broadcaster.take_overflowed(web),
            "只丢数据流不算溢出（连接不该被断）"
        );
        broadcaster.publish_atom(&atom(AtomKind::Comment, 1, "a1"));
        assert_eq!(broadcaster.queued(web), QUEUE_DATA_LIMIT + 1);
        let drained = broadcaster.drain(web);
        assert!(
            matches!(drained.last(), Some(BroadcastEvent::Atom { .. })),
            "控制流必须排在队尾、不许被丢"
        );
    }

    /// **慢客户端（审计 P1-3）**：连控制流也顶到硬上限 ⇒ 标记溢出（推送线程据此断开）。
    #[test]
    fn queue_overflow_flags_the_subscriber() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("s", PushChannel::WebSocket);
        let overshoot = 5;
        for seq in 0..QUEUE_HARD_LIMIT + overshoot {
            broadcaster.publish_job_finished(format!("job_{seq}"), "committed");
        }
        assert_eq!(
            broadcaster.queued(web),
            QUEUE_HARD_LIMIT,
            "硬上限必须把队列钉住（内存 DoS 的边界）"
        );
        assert_eq!(
            broadcaster.stats().queue_dropped_overflow,
            overshoot as u64,
            "越过硬上限的每个事件都要计数"
        );
        assert!(broadcaster.take_overflowed(web), "越过硬上限必须标记溢出");
        assert!(!broadcaster.take_overflowed(web), "标记只能取一次");
        broadcaster.publish_job_finished("job_after", "committed");
        assert_eq!(
            broadcaster.queued(web),
            QUEUE_HARD_LIMIT,
            "已溢出后不再入队（等推送线程断开该连接）"
        );
    }

    /// **控制流不丢**（审计 P1-3）：硬上限被占满时，先挤掉更旧的数据流再入队。
    #[test]
    fn control_flow_evicts_queued_data_before_overflowing() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("s", PushChannel::WebSocket);
        let keys = vec![TileKey::new(0, 0)];
        for _ in 0..QUEUE_DATA_LIMIT {
            broadcaster.publish_tiles(256, &keys);
        }
        for seq in 0..(QUEUE_HARD_LIMIT - QUEUE_DATA_LIMIT) {
            broadcaster.publish_job_finished(format!("job_{seq}"), "committed");
        }
        assert_eq!(broadcaster.queued(web), QUEUE_HARD_LIMIT);
        broadcaster.publish_job_finished("job_evict", "committed");
        assert_eq!(broadcaster.queued(web), QUEUE_HARD_LIMIT, "上限仍被钉住");
        assert_eq!(
            broadcaster.stats().queue_dropped_data,
            1,
            "被挤掉的是数据流（可重取），不是控制流"
        );
        assert!(
            !broadcaster.take_overflowed(web),
            "队列里还有数据流可挤 ⇒ 不算溢出"
        );
        for seq in 0..QUEUE_DATA_LIMIT - 1 {
            broadcaster.publish_job_finished(format!("job_more_{seq}"), "committed");
        }
        assert!(!broadcaster.take_overflowed(web), "还有数据流可挤");
        broadcaster.publish_job_finished("job_last", "committed");
        assert!(
            broadcaster.take_overflowed(web),
            "队列全是原子 ⇒ 读不动的证据 ⇒ 必须溢出"
        );
    }

    /// 退订要同时清掉溢出标记（否则同一 id 的残留状态会误伤后续判断）。
    #[test]
    fn unsubscribe_clears_overflow_flag() {
        let mut broadcaster = Broadcaster::new();
        let web = broadcaster.subscribe("s", PushChannel::WebSocket);
        for seq in 0..QUEUE_HARD_LIMIT + 1 {
            broadcaster.publish_job_finished(format!("job_{seq}"), "committed");
        }
        assert!(broadcaster.unsubscribe(web));
        assert!(
            !broadcaster.take_overflowed(web),
            "退订必须清掉溢出标记（否则标记会留在集合里）"
        );
    }

    #[test]
    fn fg09_presence_event_roundtrip_and_delivery() {
        let mut hub = Broadcaster::new();
        let sub = hub.subscribe("session:a", PushChannel::WebSocket);
        let deliveries = hub.publish_presence("alice", PresenceAction::Cursor, Some([120.0, 45.5]));
        assert_eq!(deliveries.len(), 1);
        assert_eq!(deliveries[0].subscriber, sub);
        let json = serde_json::to_value(&deliveries[0].event).expect("serialize presence");
        assert_eq!(json["event"], "presence");
        assert_eq!(json["actor"], "alice");
        assert_eq!(json["action"], "cursor");
        assert_eq!(json["cursor"], serde_json::json!([120.0, 45.5]));
    }
}
