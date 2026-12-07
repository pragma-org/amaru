// Copyright 2026 PRAGMA
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    rc::Rc,
    time::Instant,
};

use self::{
    governance_summary::GovernanceSummary,
    log_buffer::LogBuffer,
    log_selection::LogSelection,
    mempool_state::MempoolState,
    proposal_activity::{ProposalActivity, proposal_id},
    rate_counter::RateCounter,
    stake_snapshot_state::StakeSnapshotState,
    telemetry_event::TelemetryEvent,
    text_selection::{HeldCell, TextClick, TextDrag, TextPress},
    tip_state::TipState,
};
use crate::{
    config::Config,
    events::{SystemSample, TelemetryRecord},
    startup::StartupContext,
};

mod command_menu;
mod exponential_moving_average;
mod governance_summary;
mod initial_stake_distribution_state;
mod interaction;
mod interaction_mode;
mod key_aliases;
mod level_filter;
mod log_buffer;
mod log_selection;
mod log_time;
mod mempool_state;
mod metrics_update;
mod page;
mod pane_mode;
mod peer_state;
mod prompt;
mod proposal_activity;
mod queries;
mod rate_counter;
mod scroll_focus;
pub(crate) mod scrollbar;
mod stake_snapshot_state;
mod target_filter;
mod telemetry_event;
mod telemetry_update;
mod terminal_event_outcome;
pub(crate) mod text_selection;
mod tip_state;

pub(crate) use text_selection::TextPane;

pub(crate) use self::{
    command_menu::CommandMenu,
    key_aliases::{ENVIRONMENT_VARIABLE, KeyAliases},
    log_time::utc_compact_stamp,
};
pub use self::{
    initial_stake_distribution_state::InitialStakeDistributionState,
    interaction_mode::InteractionMode,
    level_filter::LevelFilter,
    log_buffer::{LogViewItem, RetentionTier},
    page::Page,
    pane_mode::PaneMode,
    peer_state::{PeerState, PeerUse},
    prompt::{PromptKind, PromptState},
    scroll_focus::ScrollFocus,
    target_filter::TargetFilter,
    terminal_event_outcome::TerminalEventOutcome,
};

#[derive(Debug)]
pub struct Model {
    pub startup: StartupContext,
    pub page: Page,
    pub interaction_mode: InteractionMode,
    pub(crate) command_menu: CommandMenu,
    pub log_pane_mode: PaneMode,
    pub peer_pane_mode: PaneMode,
    pub proposal_pane_mode: PaneMode,
    pub scroll_focus: ScrollFocus,
    pub level_filter: LevelFilter,
    pub target_filter: TargetFilter,
    pub text_filter_pattern: String,
    pub highlight_pattern: String,
    pub prompt: Option<PromptState>,
    key_aliases: KeyAliases,
    pub catching_up: bool,
    /// Block height of the latest tip this node adopted.
    pub adopted_block_height: Option<u64>,
    pub log_scroll: usize,
    pub log_hscroll: usize,
    pub log_wrap: bool,
    pub log_scrollbar_focused: bool,
    log_scrollbar_drag: bool,
    log_select_drag: bool,
    text_press: Option<TextPress>,
    text_drag: Option<TextDrag>,
    last_text_click: Option<TextClick>,
    held_cells: Vec<HeldCell>,
    copy_status: Option<String>,
    pub peer_scroll: usize,
    pub proposal_scroll: usize,
    pub config_scroll: usize,
    pub created_at: Instant,
    pub tip: Option<TipState>,
    pub tip_sync_origin: Option<(u64, Instant)>,
    pub stake_snapshot: Option<StakeSnapshotState>,
    pub treasury: Option<u64>,
    pub reserves: Option<u64>,
    pub fees: Option<u64>,
    pub donations: Option<u64>,
    pub mempool: MempoolState,
    pub protocol_version: String,
    pub governance: GovernanceSummary,
    pub epoch_overlay_exists: bool,
    pub rewards_ready: bool,
    /// One row per connection id. A reconnect for the same socket and bootstrap name drops the older row.
    pub peers: BTreeMap<String, PeerState>,
    /// Connection ids already closed, so a late span does not recreate the row.
    closed_connections: BTreeSet<String>,
    /// `peer.resolved` cache: dial address → bootstrap name (omitted when the candidate was already a Peer).
    resolved_candidates: BTreeMap<String, String>,
    pub logs: LogBuffer,
    text_filter: Option<regex::Regex>,
    highlight: Option<regex::Regex>,
    log_cursor: Option<Rc<TelemetryRecord>>,
    log_selection: Option<LogSelection>,
    log_export_status: Option<String>,
    logs_viewport_rows: usize,
    logs_viewport_columns: usize,
    peers_viewport_rows: usize,
    proposals_viewport_rows: usize,
    config_viewport_rows: usize,
    pub system_sample: Option<SystemSample>,
    pub block_rate: RateCounter,
    pub transaction_rate: RateCounter,
    pub recent_rollbacks: VecDeque<(Instant, usize)>,
    pub initial_stake_distribution_order: Vec<u64>,
    pub initial_stake_distributions: BTreeMap<u64, InitialStakeDistributionState>,
    pub initial_stake_distributions_ready: bool,
    pub proposal_order: VecDeque<String>,
    pub proposals_by_id: BTreeMap<String, ProposalActivity>,
    config: Config,
}

impl Model {
    pub fn new(config: Config, startup: StartupContext) -> Self {
        Self {
            protocol_version: startup.protocol_version.clone(),
            startup,
            page: Page::Amaru,
            interaction_mode: InteractionMode::Normal,
            command_menu: CommandMenu::Default,
            log_pane_mode: PaneMode::Normal,
            peer_pane_mode: PaneMode::Normal,
            proposal_pane_mode: PaneMode::Normal,
            scroll_focus: ScrollFocus::Logs,
            level_filter: LevelFilter::Info,
            target_filter: TargetFilter::All,
            text_filter_pattern: String::new(),
            highlight_pattern: String::new(),
            prompt: None,
            key_aliases: KeyAliases::default(),
            catching_up: true,
            adopted_block_height: None,
            log_scroll: 0,
            log_hscroll: 0,
            log_wrap: true,
            log_scrollbar_focused: false,
            log_scrollbar_drag: false,
            log_select_drag: false,
            text_press: None,
            text_drag: None,
            last_text_click: None,
            held_cells: Vec::new(),
            copy_status: None,
            peer_scroll: 0,
            proposal_scroll: 0,
            config_scroll: 0,
            created_at: Instant::now(),
            tip: None,
            tip_sync_origin: None,
            stake_snapshot: None,
            treasury: None,
            reserves: None,
            fees: None,
            donations: None,
            mempool: MempoolState { tx_count: 0, size_bytes: 0, updated_at: Instant::now() },
            governance: GovernanceSummary::default(),
            epoch_overlay_exists: false,
            rewards_ready: false,
            peers: BTreeMap::default(),
            closed_connections: BTreeSet::default(),
            resolved_candidates: BTreeMap::default(),
            logs: LogBuffer::new(config.log_retention_bytes),
            text_filter: None,
            highlight: None,
            log_cursor: None,
            log_selection: None,
            log_export_status: None,
            logs_viewport_rows: 10,
            logs_viewport_columns: 80,
            peers_viewport_rows: 10,
            proposals_viewport_rows: 10,
            config_viewport_rows: 10,
            system_sample: None,
            block_rate: RateCounter::new(config.block_sample_capacity),
            transaction_rate: RateCounter::new(config.transaction_sample_capacity),
            recent_rollbacks: VecDeque::default(),
            initial_stake_distribution_order: Vec::default(),
            initial_stake_distributions: BTreeMap::default(),
            initial_stake_distributions_ready: false,
            proposal_order: VecDeque::default(),
            proposals_by_id: BTreeMap::default(),
            config,
        }
    }

    pub fn is_ready(&self, now: Instant) -> bool {
        if self.initial_stake_distributions_ready {
            return true;
        }

        if !self.initial_stake_distribution_order.is_empty() {
            return false;
        }

        self.tip.is_some()
            || self.stake_snapshot.is_some()
            || now.duration_since(self.created_at) >= self.config.splash_timeout
    }

    pub fn initial_stake_distributions(&self) -> impl Iterator<Item = &InitialStakeDistributionState> {
        self.initial_stake_distribution_order.iter().filter_map(|epoch| self.initial_stake_distributions.get(epoch))
    }

    pub(crate) fn set_key_aliases(&mut self, key_aliases: KeyAliases) {
        self.key_aliases = key_aliases;
    }

    pub(crate) fn key_label(&self, key: &str) -> String {
        self.key_aliases.label(key).unwrap_or_else(|| key.to_owned())
    }

    pub(crate) fn page_navigation_key_label(&self) -> &'static str {
        self.key_aliases.page_navigation_label()
    }

    pub(crate) fn scroll_navigation_key_label(&self) -> &'static str {
        self.key_aliases.scroll_navigation_label()
    }
}

pub fn render_fields(record: &TelemetryRecord) -> String {
    record.to_fields_string()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use amaru_metrics::{MetricsEvent, system::SystemMetrics};
    use amaru_observability::amaru::{blockperf, consensus, ledger, protocols};
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::layout::Rect;
    use tracing::Level;

    use super::*;
    use crate::{
        events::{FieldValue, Message, TelemetryRecord},
        startup::ProcessInfo,
        ui::{
            Views,
            text_map::{push_address_cell, push_plain_cell},
        },
    };

    fn telemetry_record<const N: usize>(
        at: Instant,
        target: &str,
        name: &str,
        fields: [(&str, FieldValue); N],
    ) -> TelemetryRecord {
        TelemetryRecord {
            level: Level::INFO,
            target: target.into(),
            name: name.into(),
            at,
            wall_time: std::time::SystemTime::UNIX_EPOCH,
            fields: fields.into_iter().map(|(name, value)| (name.into(), value)).collect(),
            parents: Vec::new(),
            span_name: None,
            id: None,
            parent_id: None,
        }
    }

    macro_rules! telemetry {
        ($schema:path $(, $field:path => $value:expr )* $(,)?) => {
            telemetry_at!(Instant::now(), $schema $(, $field => $value )*)
        };
    }

    macro_rules! telemetry_at {
        ($at:expr, $schema:path $(, $field:path => $value:expr )* $(,)?) => {
            telemetry_record(
                $at,
                <$schema>::TARGET,
                <$schema>::NAME,
                [$(($field, FieldValue::from($value))),*],
            )
        };
    }

    fn metric(at: Instant, event: MetricsEvent) -> Message {
        Message::Metrics(crate::events::MetricRecord { at, event })
    }

    fn fixture_startup_context() -> StartupContext {
        StartupContext {
            process: ProcessInfo {
                pid: 42,
                network: "preview".into(),
                software_version: "10.11.0 (abc123)".into(),
                target: "darwin/aarch64".into(),
            },
            protocol_version: "10.11".into(),
            mempool_max_bytes: 180_224,
            epoch_length: 86_400,
            active_slot_coeff_inverse: 20,
            consensus_security_param: 432,
            max_lovelace_supply: 45_000_000_000_000_000,
            system_start_millis: 1_666_656_000_000,
            era_history: None,
            runtime_sections: Vec::default(),
            protocol_sections: Vec::default(),
        }
    }

    #[test]
    fn updates_tip_from_public_event() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::tip::UPDATE,
            ledger::tip::UPDATE::FIELD_SLOT => 1u64,
            ledger::tip::UPDATE::FIELD_HEADER_HASH => "abc",
            ledger::tip::UPDATE::FIELD_BLOCK_HEIGHT => 2u64,
            ledger::tip::UPDATE::FIELD_TX_COUNT => 7u64,
            ledger::tip::UPDATE::FIELD_EPOCH => 3u64,
            ledger::tip::UPDATE::FIELD_SLOT_IN_EPOCH => 4u64,
            ledger::tip::UPDATE::FIELD_DENSITY => 0.5f64,
            ledger::tip::UPDATE::FIELD_CURRENT_KES_PERIOD => 5u64,
            ledger::tip::UPDATE::FIELD_REMAINING_KES_PERIODS => 6u64,
        )));

        let tip = model.tip.expect("tip must be recorded");
        assert_eq!(tip.slot, 1);
        assert_eq!(tip.epoch, 3);
        assert_eq!(tip.block_height, 2);
    }

    #[test]
    fn records_process_memory_from_system_metrics() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let at = Instant::now();

        model.handle_message(metric(
            at,
            MetricsEvent::SystemMetrics(SystemMetrics {
                runtime_seconds: 1,
                cpu_percent: 12.5,
                process_memory_bytes: 15_000,
                process_memory_live_resident: 9_000,
                process_memory_available_virtual: 12_000,
                memory_used_bytes: 100_000,
                memory_total_bytes: 200_000,
                disk_read_bytes: 300,
                disk_write_bytes: 400,
                disk_live_read_bytes: 30,
                disk_live_write_bytes: 40,
                host_live_read_bytes: 300,
                host_live_write_bytes: 500,
                open_files: 5,
            }),
        ));
        model.handle_message(metric(
            at + Duration::from_secs(6),
            MetricsEvent::SystemMetrics(SystemMetrics {
                runtime_seconds: 2,
                cpu_percent: 14.5,
                process_memory_bytes: 16_000,
                process_memory_live_resident: 9_500,
                process_memory_available_virtual: 12_500,
                memory_used_bytes: 110_000,
                memory_total_bytes: 210_000,
                disk_read_bytes: 350,
                disk_write_bytes: 450,
                disk_live_read_bytes: 35,
                disk_live_write_bytes: 45,
                host_live_read_bytes: 350,
                host_live_write_bytes: 550,
                open_files: 6,
            }),
        ));

        assert_eq!(model.system_sample.as_ref().map(|sample| sample.process_memory_bytes), Some(16_000));
        assert_eq!(model.system_sample.as_ref().map(|sample| sample.rss_bytes), Some(9_500));
    }

    #[test]
    fn records_throughput_from_roll_forwards_transaction_validations_and_system_samples_from_metrics() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let at = model.created_at + Duration::from_secs(1);

        model.handle_message(metric(
            at,
            MetricsEvent::SystemMetrics(SystemMetrics {
                runtime_seconds: 1,
                cpu_percent: 12.5,
                process_memory_bytes: 18_000,
                process_memory_live_resident: 9_000,
                process_memory_available_virtual: 12_000,
                memory_used_bytes: 100_000,
                memory_total_bytes: 200_000,
                disk_read_bytes: 300,
                disk_write_bytes: 400,
                disk_live_read_bytes: 30,
                disk_live_write_bytes: 40,
                host_live_read_bytes: 300,
                host_live_write_bytes: 500,
                open_files: 5,
            }),
        ));
        model.handle_message(Message::Telemetry(telemetry_at!(
            at + Duration::from_millis(500),
            ledger::state::ROLL_FORWARD,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            at + Duration::from_millis(500),
            ledger::tip::UPDATE,
            ledger::tip::UPDATE::FIELD_SLOT => 100u64,
            ledger::tip::UPDATE::FIELD_HEADER_HASH => "abc",
            ledger::tip::UPDATE::FIELD_BLOCK_HEIGHT => 42u64,
            ledger::tip::UPDATE::FIELD_TX_COUNT => 7u64,
            ledger::tip::UPDATE::FIELD_EPOCH => 1u64,
            ledger::tip::UPDATE::FIELD_SLOT_IN_EPOCH => 10u64,
            ledger::tip::UPDATE::FIELD_DENSITY => 0.5f64,
            ledger::tip::UPDATE::FIELD_CURRENT_KES_PERIOD => 2u64,
            ledger::tip::UPDATE::FIELD_REMAINING_KES_PERIODS => 3u64,
        )));
        for index in 0..7 {
            model.handle_message(Message::Telemetry(telemetry_at!(
                at + Duration::from_millis(500 + index),
                ledger::transaction::VALIDATE,
                ledger::transaction::VALIDATE::FIELD_ID => format!("tx-{index}"),
            )));
        }
        model.handle_message(metric(
            at + Duration::from_secs(1),
            MetricsEvent::SystemMetrics(SystemMetrics {
                runtime_seconds: 2,
                cpu_percent: 12.5,
                process_memory_bytes: 18_000,
                process_memory_live_resident: 9_000,
                process_memory_available_virtual: 12_000,
                memory_used_bytes: 100_000,
                memory_total_bytes: 200_000,
                disk_read_bytes: 300,
                disk_write_bytes: 400,
                disk_live_read_bytes: 30,
                disk_live_write_bytes: 40,
                host_live_read_bytes: 300,
                host_live_write_bytes: 500,
                open_files: 5,
            }),
        ));

        assert_eq!(model.recent_blocks_count(), 1);
        assert_eq!(model.recent_transactions_count(), 7);
        assert_eq!(model.blocks_per_second(), 1.0);
        assert_eq!(model.transactions_per_second(), 7.0);
        assert_eq!(model.system_sample.as_ref().map(|sample| sample.process_memory_bytes), Some(18_000));
        assert_eq!(model.system_sample.as_ref().map(|sample| sample.memory_total_bytes), Some(200_000));
        assert_eq!(model.system_sample.as_ref().map(|sample| sample.host_live_read_bytes), Some(300));
    }

    #[test]
    fn updates_peer_rtt() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::keepalive::peer::ROUND_TRIP,
            protocols::keepalive::peer::ROUND_TRIP::FIELD_PEER => "1.2.3.4:3001",
            protocols::keepalive::peer::ROUND_TRIP::FIELD_CONN_ID => "7",
            protocols::keepalive::peer::ROUND_TRIP::FIELD_ROUND_TRIP_MICROS => 12_345u64,
        )));

        let peer = model.peers.get("7").expect("peer must exist");
        assert_eq!(peer.last_rtt_micros, Some(12_345));
    }

    #[test]
    fn peer_row_tracks_upstream_and_downstream_use() {
        use crate::model::peer_state::PeerUse;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Inbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => true,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "none",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "maintenance",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::REMOTE_USE,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::REMOTE_USE::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_REMOTE_USE => "diffusion",
        )));

        let peer = model.peers.get("4").expect("connection 4");
        assert!(peer.inbound);
        assert_eq!(peer.local_use, PeerUse::Maintenance);
        assert_eq!(peer.remote_use, PeerUse::Diffusion);

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 9u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));

        // The later connection is the same socket with no distinct bootstrap name, so it
        // replaces connection 4. Its row must not inherit that connection's direction or use.
        assert!(!model.peers.contains_key("4"));
        assert!(model.closed_connections.contains("4"));
        let other = model.peers.get("9").expect("connection 9");
        assert_eq!(other.local_use, PeerUse::Diffusion);
        assert_eq!(other.remote_use, PeerUse::None);
        assert!(!other.inbound);
    }

    #[test]
    fn remote_use_before_connected_is_applied_when_the_bearer_is_adopted() {
        use crate::model::peer_state::PeerUse;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::REMOTE_USE,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::REMOTE_USE::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_REMOTE_USE => "maintenance",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::REMOTE_USE,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::REMOTE_USE::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_REMOTE_USE => "diffusion",
        )));
        let early = model.peers.get("4").expect("connection exists before adoption");
        assert_eq!(early.remote_use, PeerUse::Diffusion);
        assert!(!early.connected);

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Inbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => true,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "none",
        )));

        let peer = model.peers.get("4").expect("peer must exist");
        assert_eq!(peer.remote_use, PeerUse::Diffusion);
        assert!(peer.connected);
    }

    #[test]
    fn remote_use_for_another_bearer_is_not_applied_on_adopt() {
        use crate::model::peer_state::PeerUse;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::REMOTE_USE,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::REMOTE_USE::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::REMOTE_USE::FIELD_REMOTE_USE => "diffusion",
        )));
        assert_eq!(model.peers.get("4").expect("measured connection").remote_use, PeerUse::Diffusion);
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 9u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Inbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => true,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "none",
        )));

        // Adopting the later bearer retires connection 4 and must not take its remote use.
        let adopted = model.peers.get("9").expect("adopted connection");
        assert_eq!(adopted.remote_use, PeerUse::None);
        assert!(!model.peers.contains_key("4"));
        assert!(model.closed_connections.contains("4"));
    }

    #[test]
    fn local_use_before_connected_is_not_replaced_by_adoption() {
        use crate::model::peer_state::PeerUse;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => true,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "none",
        )));

        let peer = model.peers.get("4").expect("connection");
        assert_eq!(peer.local_use, PeerUse::Diffusion);
        assert!(!peer.inbound);
    }

    #[test]
    fn a_closed_connection_is_removed_and_not_restored() {
        use crate::model::peer_state::PeerUse;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::DISCONNECTED,
            protocols::peer_selection::peer::DISCONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::DISCONNECTED::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::DISCONNECTED::FIELD_DIRECTION => "Outbound",
        )));
        assert!(!model.peers.contains_key("4"));

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        assert!(!model.peers.contains_key("4"));

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 5u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        assert_eq!(model.peers.get("5").expect("replacement").local_use, PeerUse::Diffusion);
    }

    #[test]
    fn a_reconnect_replaces_the_older_row_for_the_same_peer_and_candidate() {
        use crate::model::peer_state::PeerState;

        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "relay.example:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "snapshot",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.9.9.9:3001",
        )));
        model.peers.insert("7".into(), PeerState::new("10.9.9.9:3001".into(), Instant::now()));
        model.peers.insert("8".into(), PeerState::new("10.8.8.8:3001".into(), Instant::now()));

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.9.9.9:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.9.9.9:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 5u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));

        assert!(!model.peers.contains_key("4"));
        assert!(model.closed_connections.contains("4"));
        assert_eq!(model.peers.get("5").expect("newer connection").candidate_label(), Some("relay.example:3001"));
        assert!(model.peers.get("7").expect("unnamed row").candidate.is_none());
        assert!(model.peers.contains_key("8"));

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.9.9.9:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 4u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "diffusion",
        )));
        assert!(!model.peers.contains_key("4"), "a late span must not restore the replaced connection");
    }

    #[test]
    fn a_second_bootstrap_name_for_the_same_socket_keeps_the_existing_row() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "relay-a.example:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "static",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.1.1.1:3001",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.1.1.1:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 4u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => true,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "relay-b.example:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "static",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.1.1.1:3001",
        )));

        let first = model.peers.get("4").expect("first connection");
        assert_eq!(first.candidate_label(), Some("relay-a.example:3001"));

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::manager::peer::LOCAL_USE_APPLIED,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_PEER => "10.1.1.1:3001",
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_CONN_ID => 5u64,
            protocols::manager::peer::LOCAL_USE_APPLIED::FIELD_LOCAL_USE => "maintenance",
        )));

        assert!(model.peers.contains_key("4"), "the first connection stays");
        assert!(!model.closed_connections.contains("4"));
        assert_eq!(model.peers.get("4").and_then(|peer| peer.candidate_label()), Some("relay-a.example:3001"));
        assert_eq!(model.peers.get("5").and_then(|peer| peer.candidate_label()), Some("relay-b.example:3001"));
    }

    #[test]
    fn caches_resolved_candidate_for_later_peer_row() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "relay.example:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "static",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.9.9.9:3001",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.9.9.9:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 1u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => false,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "diffusion",
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.candidate_label(), Some("relay.example:3001"));
    }

    #[test]
    fn resolved_socket_candidate_is_not_shown() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "10.9.9.9:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "static",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.9.9.9:3001",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::keepalive::peer::ROUND_TRIP,
            protocols::keepalive::peer::ROUND_TRIP::FIELD_PEER => "10.9.9.9:3001",
            protocols::keepalive::peer::ROUND_TRIP::FIELD_CONN_ID => 3u64,
            protocols::keepalive::peer::ROUND_TRIP::FIELD_ROUND_TRIP_MICROS => 1_000u64,
        )));

        let peer = model.peers.get("3").expect("peer must exist");
        assert_eq!(peer.candidate, None);
        assert_eq!(peer.candidate_label(), None);
    }

    #[test]
    fn resolved_candidate_updates_an_existing_peer_row() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.8.8.8:6000",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 1u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => false,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "pool.example",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "snapshot",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.8.8.8:6000",
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.candidate_label(), Some("pool.example"));
    }

    #[test]
    fn resolved_cache_survives_peer_prune() {
        let mut model = Model::new(
            Config { peer_inactivity_timeout: Duration::from_secs(30), ..Config::default() },
            fixture_startup_context(),
        );
        let first = Instant::now();
        let later = first + Duration::from_secs(31);

        model.handle_message(Message::Telemetry(telemetry_at!(
            first,
            protocols::peer_selection::peer::RESOLVED,
            protocols::peer_selection::peer::RESOLVED::FIELD_CANDIDATE => "relay.example:3001",
            protocols::peer_selection::peer::RESOLVED::FIELD_ORIGIN => "static",
            protocols::peer_selection::peer::RESOLVED::FIELD_PEER => "10.9.9.9:3001",
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            first,
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.9.9.9:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 1u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => false,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "diffusion",
        )));
        model.handle_message(metric(
            later,
            MetricsEvent::SystemMetrics(SystemMetrics { process_memory_bytes: 1, ..SystemMetrics::default() }),
        ));
        assert!(!model.peers.contains_key("1"));

        model.handle_message(Message::Telemetry(telemetry_at!(
            later,
            protocols::peer_selection::peer::CONNECTED,
            protocols::peer_selection::peer::CONNECTED::FIELD_PEER => "10.9.9.9:3001",
            protocols::peer_selection::peer::CONNECTED::FIELD_CONN_ID => 2u64,
            protocols::peer_selection::peer::CONNECTED::FIELD_DIRECTION => "Outbound",
            protocols::peer_selection::peer::CONNECTED::FIELD_FULL_DUPLEX => false,
            protocols::peer_selection::peer::CONNECTED::FIELD_LOCAL_USE => "diffusion",
        )));

        let peer = model.peers.get("2").expect("peer must exist");
        assert_eq!(peer.candidate_label(), Some("relay.example:3001"));
    }

    #[test]
    fn sorts_peers_by_ascending_rtt() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = Instant::now();

        let mut fast = PeerState::new("fast.example:3001".into(), now);
        fast.last_rtt_micros = Some(5_000);

        let mut unknown = PeerState::new("unknown.example:3001".into(), now);
        unknown.last_rtt_micros = None;

        let mut slow = PeerState::new("slow.example:3001".into(), now);
        slow.last_rtt_micros = Some(15_000);

        model.peers.insert(fast.address.clone(), fast);
        model.peers.insert(unknown.address.clone(), unknown);
        model.peers.insert(slow.address.clone(), slow);

        let peers = model.sorted_peers();
        let addresses = peers.iter().map(|peer| peer.address.as_str()).collect::<Vec<_>>();

        assert_eq!(addresses, vec!["fast.example:3001", "slow.example:3001", "unknown.example:3001"]);
    }

    #[test]
    fn prunes_stale_peers_after_the_inactivity_timeout() {
        let mut model = Model::new(
            Config { peer_inactivity_timeout: Duration::from_secs(30), ..Config::default() },
            fixture_startup_context(),
        );
        let stale_at = Instant::now();
        let now = stale_at + Duration::from_secs(31);

        model.peers.insert("1".into(), PeerState::new("stale.example:3001".into(), stale_at));
        model.peers.insert("2".into(), PeerState::new("recent.example:3001".into(), now - Duration::from_secs(1)));

        model.handle_message(metric(
            now,
            MetricsEvent::SystemMetrics(SystemMetrics { process_memory_bytes: 1, ..SystemMetrics::default() }),
        ));

        assert!(!model.peers.contains_key("1"));
        assert!(model.peers.contains_key("2"));
    }

    #[test]
    fn tracks_peer_header_lifecycle_emas() {
        let mut model = Model::new(Config { peer_timing_capacity: 2, ..Config::default() }, fixture_startup_context());
        let now = model.created_at;
        model.peers.insert("1".into(), PeerState::new("1.2.3.4:3001".into(), now));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 9_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 2_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 5_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 11_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_ADOPT_MICROS => 4_000u64,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(1),
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 15_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 4_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 7_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 15_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_ADOPT_MICROS => 4_000u64,
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), Some(13_000));
        assert_eq!(peer.mean_query_header_micros(), Some(3_333));
        assert_eq!(peer.mean_get_block_micros(), Some(6_333));
        assert_eq!(peer.mean_adopt_block_micros(), Some(4_000));
    }

    #[test]
    fn peer_header_lifecycle_emas_follow_the_latest_sample_when_smoothing_is_one() {
        let config = Config { peer_timing_capacity: 1, ..Config::default() };
        let mut model = Model::new(config, fixture_startup_context());
        let now = model.created_at;
        model.peers.insert("1".into(), PeerState::new("1.2.3.4:3001".into(), now));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 9_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 2_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 5_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 11_000u64,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(10),
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 15_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 4_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 7_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 15_000u64,
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.mean_query_header_micros(), Some(4_000));
        assert_eq!(peer.mean_slot_start_to_header_micros(), Some(15_000));
    }

    #[test]
    fn slot_start_timing_is_hidden_while_catching_up() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        model.peers.insert("1".into(), PeerState::new("1.2.3.4:3001".into(), now));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 9_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 2_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 5_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 11_000u64,
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), None);

        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(1),
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 100u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(2),
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 100u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 100u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(3),
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 3_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 1_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 2_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 5_000u64,
        )));

        let peer = model.peers.get("1").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), Some(3_000));
    }

    fn mark_caught_up(model: &mut Model, at: Instant) {
        model.handle_message(Message::Telemetry(telemetry_at!(
            at,
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
    }

    fn mark_catching_up(model: &mut Model, at: Instant) {
        model.handle_message(Message::Telemetry(telemetry_at!(
            at,
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => 10u64,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => 100u64,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
    }

    fn push_lifecycle(model: &mut Model, at: Instant, observe: u64, wait: u64, fetch: u64, forward: u64, adopt: u64) {
        model.handle_message(Message::Telemetry(telemetry_at!(
            at,
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "1.2.3.4:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => observe,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => wait,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => fetch,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => forward,
            consensus::perf::header::LIFECYCLE::FIELD_ADOPT_MICROS => adopt,
        )));
    }

    fn arrival_shares(peer: &PeerState) -> (Option<u64>, Option<u64>, Option<u64>) {
        (
            peer.live_arrival_share_percent(1_000_000),
            peer.live_arrival_share_percent(3_000_000),
            peer.live_arrival_share_percent(5_000_000),
        )
    }

    #[test]
    fn adopt_uses_adopt_micros_not_the_forward_residual() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;

        // 11_000 - 2_000 - 5_000 = 4_000, which is not the recorded adopt time.
        push_lifecycle(&mut model, now, 9_000, 2_000, 5_000, 11_000, 9_000);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(peer.mean_adopt_block_micros(), Some(9_000));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::perf::header::LIFECYCLE,
            consensus::perf::header::LIFECYCLE::FIELD_PEER => "5.6.7.8:3001",
            consensus::perf::header::LIFECYCLE::FIELD_OUTCOME => "valid",
            consensus::perf::header::LIFECYCLE::FIELD_SLOT_START_TO_HEADER_MICROS => 9_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_WAIT_MICROS => 2_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_BLOCK_FETCH_MICROS => 5_000u64,
            consensus::perf::header::LIFECYCLE::FIELD_FORWARD_MICROS => 11_000u64,
        )));
        let peer = model.peers.get("5.6.7.8:3001").expect("peer must exist");
        assert_eq!(peer.mean_adopt_block_micros(), None);
    }

    #[test]
    fn live_arrival_of_500ms_counts_in_all_three_shares() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        mark_caught_up(&mut model, now);

        push_lifecycle(&mut model, now, 100_000, 150_000, 250_000, 50_000_000, 1);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(arrival_shares(peer), (Some(100), Some(100), Some(100)));
    }

    #[test]
    fn live_arrival_of_2s_misses_one_second_and_counts_in_three_and_five() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        mark_caught_up(&mut model, now);

        push_lifecycle(&mut model, now, 400_000, 600_000, 1_000_000, 50_000_000, 1);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(arrival_shares(peer), (Some(0), Some(100), Some(100)));
    }

    #[test]
    fn live_arrival_of_4s_counts_only_within_five_seconds() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        mark_caught_up(&mut model, now);

        push_lifecycle(&mut model, now, 1_500_000, 1_500_000, 1_000_000, 50_000_000, 1);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(arrival_shares(peer), (Some(0), Some(0), Some(100)));
    }

    #[test]
    fn catching_up_sample_does_not_move_arrival_shares_or_observe() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;

        push_lifecycle(&mut model, now, 100_000, 200_000, 200_000, 50_000_000, 3_000);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), None);
        assert_eq!(arrival_shares(peer), (None, None, None));
        assert_eq!(peer.mean_query_header_micros(), Some(200_000));
        assert_eq!(peer.mean_get_block_micros(), Some(200_000));
        assert_eq!(peer.mean_adopt_block_micros(), Some(3_000));

        mark_caught_up(&mut model, now + Duration::from_secs(1));
        push_lifecycle(&mut model, now + Duration::from_secs(2), 100_000, 200_000, 200_000, 50_000_000, 1_000);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), Some(100_000));
        assert_eq!(arrival_shares(peer), (Some(100), Some(100), Some(100)));

        mark_catching_up(&mut model, now + Duration::from_secs(3));
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        let observe = peer.mean_slot_start_to_header_micros();
        let shares = arrival_shares(peer);
        let select = peer.mean_query_header_micros();
        let adopt = peer.mean_adopt_block_micros();
        assert_eq!(observe, None);
        assert_eq!(shares, (Some(100), Some(100), Some(100)));

        push_lifecycle(&mut model, now + Duration::from_secs(4), 1_500_000, 1_500_000, 1_000_000, 50_000_000, 9_000);
        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(peer.mean_slot_start_to_header_micros(), observe);
        assert_eq!(arrival_shares(peer), shares);
        assert_ne!(peer.mean_query_header_micros(), select);
        assert_ne!(peer.mean_adopt_block_micros(), adopt);
    }

    #[test]
    fn live_arrivals_keep_the_latest_peer_timing_capacity_samples() {
        let mut model = Model::new(Config { peer_timing_capacity: 2, ..Config::default() }, fixture_startup_context());
        let now = model.created_at;
        mark_caught_up(&mut model, now);

        push_lifecycle(&mut model, now, 100_000, 200_000, 200_000, 0, 1);
        push_lifecycle(&mut model, now + Duration::from_secs(1), 100_000, 200_000, 200_000, 0, 1);
        push_lifecycle(&mut model, now + Duration::from_secs(2), 1_500_000, 1_500_000, 1_000_000, 0, 1);

        let peer = model.peers.get("1.2.3.4:3001").expect("peer must exist");
        assert_eq!(arrival_shares(peer), (Some(50), Some(50), Some(100)));
    }

    #[test]
    fn header_announcement_score_counts_six_three_and_one() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;

        for rank in [1u64, 2, 3, 9, 1] {
            model.handle_message(Message::Telemetry(telemetry_at!(
                now,
                blockperf::header::ANNOUNCED,
                blockperf::header::ANNOUNCED::FIELD_PEER => "1.2.3.4:3001",
                blockperf::header::ANNOUNCED::FIELD_RANK => rank,
            )));
        }
        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            blockperf::header::ANNOUNCED,
            blockperf::header::ANNOUNCED::FIELD_PEER => "5.6.7.8:3001",
            blockperf::header::ANNOUNCED::FIELD_RANK => 2u64,
        )));

        assert_eq!(model.peers.get("1.2.3.4:3001").expect("peer").announcement_score(), 6 + 3 + 1 + 6);
        assert_eq!(model.peers.get("5.6.7.8:3001").expect("peer").announcement_score(), 3);
    }

    #[test]
    fn chainsync_peer_heights_follow_roll_forward_and_advertised_tip() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        adopt_height(&mut model, now, 100);

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::chainsync::ROLL_FORWARD_DONE,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_PEER => "1.2.3.4:3001",
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_CURRENT_HEIGHT => 90u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_TIP_HEIGHT => 110u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_OUTCOME => "stored",
        )));
        let peer = model.peers.get("1.2.3.4:3001").expect("peer");
        assert_eq!(peer.roll_forward_height(), Some(90));
        assert_eq!(peer.peer_tip_height(), Some(110));

        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(1),
            consensus::chainsync::ROLL_BACKWARD,
            consensus::chainsync::ROLL_BACKWARD::FIELD_PEER => "1.2.3.4:3001",
            consensus::chainsync::ROLL_BACKWARD::FIELD_TIP_HEIGHT => 80u64,
        )));
        let peer = model.peers.get("1.2.3.4:3001").expect("peer");
        assert_eq!(peer.roll_forward_height(), Some(80));
        assert_eq!(peer.peer_tip_height(), Some(80));
        assert_eq!(model.adopted_block_height, Some(100));
    }

    #[test]
    fn advertised_tip_one_behind_the_header_does_not_stick() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;
        adopt_height(&mut model, now, 100);

        // Chainsync can name a tip one block behind the header it just sent.
        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::chainsync::ROLL_FORWARD_DONE,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_PEER => "1.2.3.4:3001",
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_CURRENT_HEIGHT => 101u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_TIP_HEIGHT => 100u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_OUTCOME => "stored",
        )));
        adopt_height(&mut model, now + Duration::from_secs(1), 101);

        let peer = model.peers.get("1.2.3.4:3001").expect("peer");
        assert_eq!(peer.roll_forward_height(), Some(101));
        assert_eq!(peer.peer_tip_height(), Some(101));
    }

    #[test]
    fn a_later_roll_forward_replaces_a_higher_advertised_tip() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let now = model.created_at;

        model.handle_message(Message::Telemetry(telemetry_at!(
            now,
            consensus::chainsync::ROLL_FORWARD_DONE,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_PEER => "1.2.3.4:3001",
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_CURRENT_HEIGHT => 90u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_TIP_HEIGHT => 110u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_OUTCOME => "stored",
        )));
        model.handle_message(Message::Telemetry(telemetry_at!(
            now + Duration::from_secs(1),
            consensus::chainsync::ROLL_FORWARD_DONE,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_PEER => "1.2.3.4:3001",
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_CURRENT_HEIGHT => 95u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_TIP_HEIGHT => 100u64,
            consensus::chainsync::ROLL_FORWARD_DONE::FIELD_OUTCOME => "stored",
        )));

        let peer = model.peers.get("1.2.3.4:3001").expect("peer");
        assert_eq!(peer.roll_forward_height(), Some(95));
        assert_eq!(peer.peer_tip_height(), Some(100));
    }

    fn adopt_height(model: &mut Model, at: Instant, height: u64) {
        model.handle_message(Message::Telemetry(telemetry_at!(
            at,
            consensus::tip::ADOPT,
            consensus::tip::ADOPT::FIELD_SLOT => 1u64,
            consensus::tip::ADOPT::FIELD_HEADER_HASH => "abc",
            consensus::tip::ADOPT::FIELD_BLOCK_HEIGHT => height,
            consensus::tip::ADOPT::FIELD_MAX_BLOCK_HEIGHT => height,
            consensus::tip::ADOPT::FIELD_SUPPRESSED => 0u32,
        )));
    }

    #[test]
    fn waits_for_initial_stake_distributions_ready_event() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        let later = model.created_at + Duration::from_secs(60);

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_BEGIN,
            ledger::stake_distribution::INITIAL_BEGIN::FIELD_EPOCH => 100u64,
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_PROGRESS,
            ledger::stake_distribution::INITIAL_PROGRESS::FIELD_EPOCH => 100u64,
            ledger::stake_distribution::INITIAL_PROGRESS::FIELD_PROGRESS => 0.42f64,
        )));

        assert!(!model.is_ready(later));
        assert_eq!(model.initial_stake_distributions().count(), 1);
        assert_eq!(model.initial_stake_distributions().next().map(|state| state.progress), Some(0.42));

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_READY,
            ledger::stake_distribution::INITIAL_READY::FIELD_EPOCHS => "100",
        )));

        assert!(model.is_ready(later));
        assert_eq!(model.initial_stake_distributions().next().map(|state| state.progress), Some(1.0));
        assert_eq!(model.initial_stake_distributions().next().map(|state| state.completed), Some(true));
    }

    #[test]
    fn initial_stake_distributions_are_ordered_by_epoch() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_BEGIN,
            ledger::stake_distribution::INITIAL_BEGIN::FIELD_EPOCH => 101u64,
        )));

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_BEGIN,
            ledger::stake_distribution::INITIAL_BEGIN::FIELD_EPOCH => 99u64,
        )));

        let epochs = model.initial_stake_distributions().map(|state| state.epoch).collect::<Vec<_>>();

        assert_eq!(epochs, vec![99, 101]);
    }

    #[test]
    fn stake_distribution_begin_closes_an_open_prompt() {
        let mut model = ready_model();
        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert!(model.prompt_is_open());

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::stake_distribution::INITIAL_BEGIN,
            ledger::stake_distribution::INITIAL_BEGIN::FIELD_EPOCH => 100u64,
        )));

        assert!(!model.prompt_is_open());
        assert!(!model.is_ready(Instant::now()));
    }

    #[test]
    fn proposal_drop_distinguishes_expired_dropped_and_enacted() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::governance::ENACTING,
            ledger::governance::ENACTING::FIELD_PROPOSAL_ID => "enacted",
            ledger::governance::ENACTING::FIELD_PROPOSAL_KIND => "constitution",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::DROP,
            ledger::proposal::DROP::FIELD_ID => "enacted",
            ledger::proposal::DROP::FIELD_EXPIRED => false,
            ledger::proposal::DROP::FIELD_RATIFIED_OR_EVICTED => true,
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::ACTIVE,
            ledger::proposal::ACTIVE::FIELD_ID => "expired",
            ledger::proposal::ACTIVE::FIELD_PROPOSAL_KIND => "hard-fork",
            ledger::proposal::ACTIVE::FIELD_PROPOSED_IN => 10u64,
            ledger::proposal::ACTIVE::FIELD_VALID_UNTIL => 12u64,
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::DROP,
            ledger::proposal::DROP::FIELD_ID => "expired",
            ledger::proposal::DROP::FIELD_EXPIRED => true,
            ledger::proposal::DROP::FIELD_RATIFIED_OR_EVICTED => false,
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::ACTIVE,
            ledger::proposal::ACTIVE::FIELD_ID => "dropped",
            ledger::proposal::ACTIVE::FIELD_PROPOSAL_KIND => "treasury-withdrawal",
            ledger::proposal::ACTIVE::FIELD_PROPOSED_IN => 10u64,
            ledger::proposal::ACTIVE::FIELD_VALID_UNTIL => 12u64,
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::DROP,
            ledger::proposal::DROP::FIELD_ID => "dropped",
            ledger::proposal::DROP::FIELD_EXPIRED => false,
            ledger::proposal::DROP::FIELD_RATIFIED_OR_EVICTED => true,
        )));

        assert_eq!(model.proposals_by_id.get("enacted").map(|proposal| proposal.status.as_str()), Some("enacted"));
        assert_eq!(model.proposals_by_id.get("expired").map(|proposal| proposal.status.as_str()), Some("expired"));
        assert_eq!(model.proposals_by_id.get("dropped").map(|proposal| proposal.status.as_str()), Some("dropped"));
    }

    #[test]
    fn proposal_drop_keeps_enacted_status_even_when_expired_flag_is_set() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        model.handle_message(Message::Telemetry(telemetry!(
            ledger::governance::ENACTING,
            ledger::governance::ENACTING::FIELD_PROPOSAL_ID => "proposal",
            ledger::governance::ENACTING::FIELD_PROPOSAL_KIND => "protocol-parameters",
        )));
        model.handle_message(Message::Telemetry(telemetry!(
            ledger::proposal::DROP,
            ledger::proposal::DROP::FIELD_ID => "proposal",
            ledger::proposal::DROP::FIELD_EXPIRED => true,
            ledger::proposal::DROP::FIELD_RATIFIED_OR_EVICTED => true,
        )));

        assert_eq!(model.proposals_by_id.get("proposal").map(|proposal| proposal.status.as_str()), Some("enacted"));
    }

    #[test]
    fn keepalive_rtt_marks_peer_as_outbound_when_direction_is_missing() {
        let startup = StartupContext {
            process: ProcessInfo {
                pid: 42,
                network: "preview".into(),
                software_version: "10.11.0 (abc123)".into(),
                target: "darwin/aarch64".into(),
            },
            protocol_version: "10.11".into(),
            mempool_max_bytes: 180_224,
            epoch_length: 86_400,
            active_slot_coeff_inverse: 20,
            consensus_security_param: 432,
            max_lovelace_supply: 45_000_000_000_000_000,
            system_start_millis: 1_666_656_000_000,
            era_history: None,
            runtime_sections: Vec::default(),
            protocol_sections: Vec::default(),
        };
        let mut model = Model::new(Config::default(), startup);

        model.handle_message(Message::Telemetry(telemetry!(
            protocols::keepalive::peer::ROUND_TRIP,
            protocols::keepalive::peer::ROUND_TRIP::FIELD_PEER => "1.2.3.4:3001",
            protocols::keepalive::peer::ROUND_TRIP::FIELD_CONN_ID => 8u64,
            protocols::keepalive::peer::ROUND_TRIP::FIELD_ROUND_TRIP_MICROS => 1_000u64,
        )));

        let peer = model.peers.get("8").expect("peer must exist");
        assert!(!peer.inbound);
        assert_eq!(peer.last_rtt_micros, Some(1_000));
    }

    #[test]
    fn keyboard_navigation_uses_semicolon_for_focus_and_control_arrows_for_large_steps() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.initial_stake_distributions_ready = true;
        for index in 0..40 {
            model.handle_message(named_log(&format!("row-{index}")));
        }
        model.sync_logs();
        model.logs_viewport_rows = 10;

        assert_eq!(model.page, Page::Amaru);
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);
        assert_eq!(model.log_pane_mode, PaneMode::Normal);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.page, Page::Amaru);
        assert_eq!(model.scroll_focus, ScrollFocus::Peers);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.peer_pane_mode, PaneMode::Maximized);
        assert_eq!(model.log_pane_mode, PaneMode::Normal);

        model.handle_key_event(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE));
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);

        model.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
        assert!(model.log_scroll > 1, "control-up should move by a full scrollbar step");

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.page, Page::Cardano);
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);

        model.handle_key_event(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE));
        assert_eq!(model.scroll_focus, ScrollFocus::Proposals);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.proposal_pane_mode, PaneMode::Maximized);
    }

    #[test]
    fn aliases_replace_keyboard_controls() {
        let mut model = ready_model();
        model.set_key_aliases(KeyAliases::parse("esc=~").unwrap());

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('~'), KeyModifiers::SHIFT)),
            TerminalEventOutcome::EnterCopyMode
        );
        assert!(model.is_copy_mode());

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(model.is_copy_mode());
    }

    #[test]
    fn config_page_uses_its_own_scroll_focus() {
        let mut model = Model::new(Config::default(), fixture_startup_context());

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );

        assert_eq!(model.page, Page::Config);
        assert_eq!(model.scroll_focus, ScrollFocus::Config);
        assert_eq!(model.config_scroll, 0);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.config_scroll, 1);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.scroll_focus, ScrollFocus::Config);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.page, Page::Cardano);
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);
    }

    #[test]
    fn shutdown_mode_ignores_follow_up_terminal_input() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.enter_shutdown_mode();

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(model.is_shutdown_mode());
        assert_eq!(model.interaction_mode, InteractionMode::Shutdown);
        assert_eq!(model.page, Page::Amaru);
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);
    }

    #[test]
    fn splash_screen_ignores_copy_mode_toggle() {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.initial_stake_distribution_order = vec![1000, 1001];

        assert!(!model.is_ready(Instant::now()));
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(!model.is_copy_mode());
        assert_eq!(model.interaction_mode, InteractionMode::Normal);
    }

    fn ready_model() -> Model {
        let mut model = Model::new(Config::default(), fixture_startup_context());
        model.initial_stake_distributions_ready = true;
        model
    }

    fn named_log(name: &str) -> Message {
        Message::Telemetry(telemetry_record(Instant::now(), "amaru::ledger", name, []))
    }

    #[test]
    fn log_filter_menu_filters_log_view_by_regex() {
        let mut model = ready_model();
        model.handle_message(named_log("keep-me"));
        model.handle_message(named_log("drop-me"));

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(model.prompt_is_open());
        for character in "keep-me".chars() {
            assert_eq!(
                model.handle_key_event(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
                TerminalEventOutcome::Continue
            );
        }
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(!model.prompt_is_open());
        model.sync_logs();

        let names: Vec<_> =
            model.log_view().iter().filter_map(|item| item.record().map(|record| record.name.clone())).collect();
        assert_eq!(names, vec!["keep-me".to_string()]);
    }

    #[test]
    fn wrap_toggle_enables_horizontal_scroll_that_survives_vertical_motion() {
        let mut model = ready_model();
        for index in 0..20 {
            model.handle_message(named_log(&format!("row-{index}")));
        }
        model.sync_logs();
        assert!(model.log_wrap);
        assert_eq!(model.log_hscroll, 0);

        model.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(model.log_hscroll, 0, "wrap on: left/right do not pan");
        assert_eq!(model.scroll_focus, ScrollFocus::Logs);

        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        model.handle_key_event(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::NONE));
        assert!(!model.log_wrap);

        model.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(model.log_hscroll, 8);
        model.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 1);
        assert_eq!(model.log_hscroll, 8, "vertical motion keeps the column offset");
        model.handle_key_event(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(model.log_hscroll, 0);
    }

    #[test]
    fn copy_mode_allows_full_log_navigation() {
        let mut model = ready_model();
        for index in 0..40 {
            model.handle_message(named_log(&format!("row-{index}")));
        }
        model.sync_logs();
        model.logs_viewport_rows = 10;

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::EnterCopyMode
        );
        assert!(model.is_copy_mode());

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL)),
            TerminalEventOutcome::Continue
        );
        assert!(model.log_scroll > 1, "control-up should move by a scrollbar step");

        model.handle_key_event(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 0);
        model.handle_key_event(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 10);
        model.handle_key_event(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 30);
        model.handle_key_event(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 0);
        assert!(model.is_copy_mode());
    }

    #[test]
    fn command_menus_require_confirmation_and_escape_returns_to_the_previous_level() {
        let mut model = ready_model();

        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert_eq!(model.command_menu, CommandMenu::Logs);
        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        assert!(model.prompt_is_open());
        model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!model.prompt_is_open());
        assert_eq!(model.command_menu, CommandMenu::Logs);
        model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(model.command_menu, CommandMenu::Default);

        model.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert_eq!(model.command_menu, CommandMenu::Quit);
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
            TerminalEventOutcome::Shutdown
        );
        model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(model.command_menu, CommandMenu::Default);

        model.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        model.handle_key_event(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(model.command_menu, CommandMenu::Default);

        model.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)),
            TerminalEventOutcome::Shutdown
        );
    }

    #[test]
    fn highlight_jumps_between_matching_lines() {
        let mut model = ready_model();
        model.handle_message(named_log("alpha-one"));
        model.handle_message(named_log("skip"));
        model.handle_message(named_log("alpha-two"));
        model.sync_logs();

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        for character in "alpha".chars() {
            model.handle_key_event(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );

        let newest = model.log_view().iter().rev().find_map(|item| item.record().map(|record| record.name.clone()));
        assert_eq!(newest.as_deref(), Some("alpha-two"));
        let newest_record = model.log_view().iter().rev().find_map(|item| item.record()).expect("newest log");
        assert!(model.log_record_is_cursor(newest_record));

        model.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        let names: Vec<_> = model
            .log_view()
            .iter()
            .filter_map(|item| {
                let record = item.record()?;
                model.log_record_is_cursor(record).then(|| record.name.clone())
            })
            .collect();
        assert_eq!(names, vec!["alpha-one".to_string()]);
    }

    fn named_log_at(name: &str, wall_time: SystemTime) -> Message {
        let mut record = telemetry_record(Instant::now(), "amaru::ledger", name, []);
        record.wall_time = wall_time;
        Message::Telemetry(record)
    }

    fn hour(hour: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(hour * 3_600)
    }

    #[test]
    fn control_arrows_scrub_logs_by_a_scrollbar_step() {
        let mut model = ready_model();
        for index in 0..40 {
            model.handle_message(named_log(&format!("row-{index}")));
        }
        model.sync_logs();
        model.logs_viewport_rows = 10;
        assert_eq!(model.log_scroll, 0);

        model.handle_key_event(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL));
        assert!(model.log_scroll > 1, "control-up should move toward older logs by a scrollbar step");
        model.handle_key_event(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 30);
        model.handle_key_event(KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(model.log_scroll, 0);
    }

    #[test]
    fn at_jumps_to_the_matching_log_time() {
        let mut model = ready_model();
        for hour_of_day in 0..24u64 {
            model.handle_message(named_log_at(&format!("h{hour_of_day}"), hour(hour_of_day)));
        }
        model.sync_logs();

        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        model.handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE));
        assert!(model.prompt_is_open());
        for character in "13:00".chars() {
            model.handle_key_event(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(!model.prompt_is_open());

        let max = 24usize.saturating_sub(10);
        assert_eq!(model.log_scroll, max.saturating_sub(13));
        let visible_start = 24 - 10 - model.log_scroll;
        let name = model.log_view()[visible_start].record().expect("record").name.as_str();
        assert_eq!(name, "h13");
    }

    #[test]
    fn clicking_the_log_scrollbar_jumps_and_starts_a_drag() {
        let mut model = ready_model();
        for index in 0..40 {
            model.handle_message(named_log(&format!("row-{index}")));
        }
        model.sync_logs();

        let views =
            Views { logs_body: Rect::new(0, 10, 40, 10), logs_scrollbar: Rect::new(39, 10, 1, 10), ..Views::default() };

        let outcome = model.handle_terminal_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 39,
                row: 10,
                modifiers: KeyModifiers::NONE,
            }),
            &views,
        );
        assert_eq!(outcome, TerminalEventOutcome::Continue);
        assert!(model.log_scrollbar_focused);
        assert_eq!(model.log_scroll, 30);

        model.handle_terminal_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 39,
                row: 19,
                modifiers: KeyModifiers::NONE,
            }),
            &views,
        );
        assert_eq!(model.log_scroll, 0);
    }

    fn named_log_level_at(name: &str, level: Level, at: Instant) -> Message {
        let mut record = telemetry_record(at, "amaru::ledger", name, []);
        record.level = level;
        Message::Telemetry(record)
    }

    fn log_hits_for(view_len: usize) -> Views {
        Views {
            logs_area: Rect::new(0, 0, 80, view_len as u16 + 2),
            logs_body: Rect::new(0, 2, 80, view_len as u16),
            log_hits: (0..view_len)
                .map(|index| crate::ui::LogLineHit { y: 2 + index as u16, view_index: index })
                .collect(),
            ..Views::default()
        }
    }

    fn click_log(model: &mut Model, views: &Views, view_index: usize) {
        let outcome = model.handle_terminal_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 10,
                row: 2 + view_index as u16,
                modifiers: KeyModifiers::NONE,
            }),
            views,
        );
        assert_eq!(outcome, TerminalEventOutcome::Continue);
    }

    fn drag_log(model: &mut Model, views: &Views, view_index: usize) {
        let outcome = model.handle_terminal_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Drag(MouseButton::Left),
                column: 10,
                row: 2 + view_index as u16,
                modifiers: KeyModifiers::NONE,
            }),
            views,
        );
        assert_eq!(outcome, TerminalEventOutcome::Continue);
    }

    fn selected_names(model: &Model) -> Vec<String> {
        model
            .log_view()
            .iter()
            .filter_map(|item| {
                let record = item.record()?;
                model.log_record_is_selected(record).then(|| record.name.clone())
            })
            .collect()
    }

    #[test]
    fn copy_mode_two_clicks_select_a_time_range() {
        let mut model = ready_model();
        let t0 = Instant::now();
        model.handle_message(named_log_level_at("warn-a", Level::WARN, t0));
        model.handle_message(named_log_level_at("debug-mid", Level::DEBUG, t0 + Duration::from_millis(1)));
        model.handle_message(named_log_level_at("warn-b", Level::WARN, t0 + Duration::from_millis(2)));
        model.handle_message(named_log_level_at("debug-after", Level::DEBUG, t0 + Duration::from_millis(3)));
        model.sync_logs();

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::EnterCopyMode
        );

        let views = log_hits_for(model.log_view().len());
        click_log(&mut model, &views, 0);
        assert_eq!(selected_names(&model), vec!["warn-a".to_string()]);
        click_log(&mut model, &views, 1);
        assert_eq!(selected_names(&model), vec!["warn-a".to_string(), "warn-b".to_string()]);
        assert_eq!(model.selected_log_count(), Some(2));
    }

    #[test]
    fn copy_mode_later_click_moves_the_nearer_end() {
        let mut model = ready_model();
        let t0 = Instant::now();
        for (index, name) in ["one", "two", "three", "four"].into_iter().enumerate() {
            model.handle_message(named_log_level_at(name, Level::INFO, t0 + Duration::from_millis(index as u64)));
        }
        model.sync_logs();
        model.enter_copy_mode();

        let views = log_hits_for(model.log_view().len());
        click_log(&mut model, &views, 0);
        click_log(&mut model, &views, 3);
        assert_eq!(selected_names(&model), vec!["one", "two", "three", "four"]);

        click_log(&mut model, &views, 1);
        assert_eq!(selected_names(&model), vec!["two", "three", "four"]);

        model.log_selection = None;
        click_log(&mut model, &views, 0);
        click_log(&mut model, &views, 3);
        click_log(&mut model, &views, 2);
        assert_eq!(selected_names(&model), vec!["one", "two", "three"]);
    }

    #[test]
    fn copy_mode_drag_selects_from_the_press_to_the_pointer() {
        let mut model = ready_model();
        let t0 = Instant::now();
        for (index, name) in ["one", "two", "three"].into_iter().enumerate() {
            model.handle_message(named_log_level_at(name, Level::INFO, t0 + Duration::from_millis(index as u64)));
        }
        model.sync_logs();
        model.enter_copy_mode();

        let views = log_hits_for(model.log_view().len());
        click_log(&mut model, &views, 0);
        drag_log(&mut model, &views, 2);
        assert_eq!(selected_names(&model), vec!["one", "two", "three"]);
    }

    #[test]
    fn log_selection_survives_level_and_text_filters_and_exports_the_visible_slice() {
        let mut model = ready_model();
        let t0 = Instant::now();
        model.handle_message(named_log_level_at("warn-a", Level::WARN, t0));
        model.handle_message(named_log_level_at("debug-mid", Level::DEBUG, t0 + Duration::from_millis(1)));
        model.handle_message(named_log_level_at("warn-b", Level::WARN, t0 + Duration::from_millis(2)));
        model.handle_message(named_log_level_at("debug-after", Level::DEBUG, t0 + Duration::from_millis(3)));
        model.sync_logs();
        model.enter_copy_mode();

        let views = log_hits_for(model.log_view().len());
        click_log(&mut model, &views, 0);
        click_log(&mut model, &views, 1);

        model.set_level_filter(LevelFilter::Debug);
        let exported = model.exported_log_text();
        assert!(exported.contains("warn-a"), "{exported}");
        assert!(exported.contains("debug-mid"), "{exported}");
        assert!(exported.contains("warn-b"), "{exported}");
        assert!(!exported.contains("debug-after"), "{exported}");
        assert!(exported.contains(" WARN "), "{exported}");
        assert!(exported.contains("DEBUG"), "{exported}");
        assert!(!exported.contains('\u{1b}'), "{exported}");
        assert_eq!(model.exported_log_line_count(), 3);

        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        model.handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        for character in "debug".chars() {
            model.handle_key_event(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE));
        }
        model.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        model.sync_logs();

        let exported = model.exported_log_text();
        assert!(exported.contains("debug-mid"), "{exported}");
        assert!(!exported.contains("warn-a"), "{exported}");
        assert!(!exported.contains("debug-after"), "{exported}");
        assert_eq!(model.exported_log_line_count(), 1);
        assert_eq!(model.selected_log_count(), Some(1));
    }

    #[test]
    fn export_without_selection_writes_every_visible_line() {
        let mut model = ready_model();
        let t0 = Instant::now();
        model.handle_message(named_log_level_at("warn-a", Level::WARN, t0));
        model.handle_message(named_log_level_at("debug-mid", Level::DEBUG, t0 + Duration::from_millis(1)));
        model.handle_message(named_log_level_at("warn-b", Level::WARN, t0 + Duration::from_millis(2)));
        model.sync_logs();
        model.enter_copy_mode();

        let exported = model.exported_log_text();
        assert!(exported.contains("warn-a"), "{exported}");
        assert!(exported.contains("warn-b"), "{exported}");
        assert!(!exported.contains("debug-mid"), "{exported}");
        assert!(exported.contains(" WARN "), "{exported}");
        assert_eq!(model.exported_log_line_count(), 2);

        model.set_level_filter(LevelFilter::Debug);
        assert_eq!(model.exported_log_line_count(), 3);
        assert!(model.exported_log_text().contains("debug-mid"));
    }

    #[test]
    fn escape_clears_selection_before_leaving_copy_mode() {
        let mut model = ready_model();
        let t0 = Instant::now();
        model.handle_message(named_log_level_at("warn-a", Level::WARN, t0));
        model.sync_logs();
        model.enter_copy_mode();

        let views = log_hits_for(model.log_view().len());
        click_log(&mut model, &views, 0);
        assert_eq!(model.selected_log_count(), Some(1));

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert!(model.is_copy_mode());
        assert_eq!(model.selected_log_count(), None);

        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            TerminalEventOutcome::ExitCopyMode
        );
        assert!(!model.is_copy_mode());
    }

    #[test]
    fn export_key_is_copy_mode_only() {
        let mut model = ready_model();
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        model.enter_copy_mode();
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::NONE)),
            TerminalEventOutcome::ExportLogs
        );
    }

    #[test]
    fn clicking_a_tier_boundary_does_not_start_a_selection() {
        let mut model = ready_model();
        let views = Views {
            logs_body: Rect::new(0, 2, 80, 1),
            log_hits: vec![crate::ui::LogLineHit { y: 2, view_index: 99 }],
            ..Views::default()
        };
        model.enter_copy_mode();
        click_log(&mut model, &views, 0);
        assert_eq!(model.selected_log_count(), None);
    }

    fn mouse_at(kind: MouseEventKind, column: u16, row: u16) -> Event {
        Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE })
    }

    #[test]
    fn double_click_on_a_peer_address_copies_the_whole_value() {
        let mut model = ready_model();
        let mut views = Views::default();
        let record = views.text_map.next_record();
        push_address_cell(&mut views.text_map, 4, 2, 8, "1.2.3.4:3001", Some("relay"), TextPane::Peers, record);

        let first = model.handle_terminal_event(mouse_at(MouseEventKind::Down(MouseButton::Left), 4, 2), &views);
        assert_eq!(first, TerminalEventOutcome::Continue);
        let outcome = model.handle_terminal_event(mouse_at(MouseEventKind::Down(MouseButton::Left), 5, 2), &views);
        let TerminalEventOutcome::CopyText { text, cells } = outcome else {
            panic!("expected the address, got {outcome:?}");
        };
        assert_eq!(text, "1.2.3.4:3001");
        assert_eq!(cells.len(), 8);
    }

    #[test]
    fn a_text_drag_ignores_page_changes() {
        let mut model = ready_model();
        let mut views = Views::default();
        let record = views.text_map.next_record();
        push_plain_cell(&mut views.text_map, 2, 3, 6, "hello", TextPane::Logs, record);
        let page = model.page;

        assert_eq!(
            model.handle_terminal_event(mouse_at(MouseEventKind::Down(MouseButton::Left), 2, 3), &views),
            TerminalEventOutcome::Continue
        );
        assert_eq!(
            model.handle_terminal_event(mouse_at(MouseEventKind::Drag(MouseButton::Left), 5, 3), &views),
            TerminalEventOutcome::StartTextDrag
        );
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
            TerminalEventOutcome::Continue
        );
        assert_eq!(model.page, page);
        assert!(model.is_text_dragging());
        assert_eq!(
            model.handle_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            TerminalEventOutcome::Shutdown
        );
    }
}
