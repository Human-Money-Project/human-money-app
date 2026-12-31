use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendVoucherTrustDto {
    pub score: f64,
    pub trust_percent: u8,
    pub is_own_voucher: bool,
    pub blocked_by_offender: bool,
    pub shortest_hops: Option<u8>,
    pub primary_bridge_did: Option<String>,
    pub primary_bridge_name: Option<String>,
    pub additional_paths_count: usize,
    pub via_guarantor: bool,
    pub primary_bridge_is_provider: bool,
    pub best_path_names: Vec<String>,
    #[serde(default)]
    pub is_direct_verified_human: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_node_key: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotSummaryDto {
    pub rated_contacts_count: usize,
    pub verified_humans_count: usize,
    pub close_confidants_count: usize,
    #[serde(default)]
    pub friends_count: usize,
    #[serde(default)]
    pub acquaintances_count: usize,
    #[serde(default)]
    pub extended_reachable_count: usize,
    #[serde(default)]
    pub friends_of_friends_count: usize,
    #[serde(default)]
    pub further_reachable_count: usize,
    #[serde(default)]
    pub reachable_network_count: usize,
    pub imported_peer_lists_count: usize,
    pub own_list_version: Option<u64>,
    pub own_list_max_hops: u8,
    pub provider_filters_count: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotProviderDto {
    pub issuer_did: String,
    pub name: String,
    pub version: u64,
    pub issued_at: u64,
    pub source_url: Option<String>,
    pub description: Option<String>,
    pub info_url: Option<String>,
    pub member_count: u32,
    pub trust_level: u8,
    pub imported_at: u64,
    pub is_stale: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotImportResultDto {
    pub sender_did: String,
    pub sender_profile: Option<super::profile::FrontendUserProfile>,
    pub imported: usize,
    pub updated: usize,
    pub merged: usize,
    pub skipped_unchanged: usize,
    pub rejected_spam: usize,
    pub is_known_contact: bool,
    pub existing_trust_level: Option<u8>,
    #[serde(default)]
    pub is_provider_filter: bool,
    pub provider_name: Option<String>,
    pub provider_member_count: Option<u32>,
    pub provider_description: Option<String>,
    pub provider_info_url: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FrontendWotNameSource {
    Contact,
    Card,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotNetworkNodeDto {
    pub node_key: String,
    pub short_id: String,
    pub display_name: Option<String>,
    pub is_known_contact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_source: Option<FrontendWotNameSource>,
    pub distance: u8,
    pub trust_level: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotNetworkEdgeDto {
    pub from_idx: usize,
    pub to_idx: usize,
    pub level: u8,
    pub is_tree: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotNetworkGraphDto {
    pub nodes: Vec<FrontendWotNetworkNodeDto>,
    pub edges: Vec<FrontendWotNetworkEdgeDto>,
    pub total_reachable: usize,
    pub total_in_depth: usize,
    pub truncated: bool,
    pub applied_max_depth: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotPathStepDto {
    pub node_key: String,
    pub short_id: String,
    pub display_name: Option<String>,
    pub is_known_contact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_source: Option<FrontendWotNameSource>,
    pub distance: u8,
    pub edge_level: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotMutualContactDto {
    pub node_key: String,
    pub short_id: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_source: Option<FrontendWotNameSource>,
    pub own_level: u8,
    pub target_level: u8,
    pub on_shortest_path: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotNodeDetailsDto {
    pub node_key: String,
    pub short_id: String,
    pub display_name: Option<String>,
    pub is_known_contact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_source: Option<FrontendWotNameSource>,
    pub distance: u8,
    pub trust_level: u8,
    pub path: Vec<FrontendWotPathStepDto>,
    pub mutual_contacts: Vec<FrontendWotMutualContactDto>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FrontendWotPathMatchDto {
    pub node_key: String,
    pub short_id: String,
    pub display_name: Option<String>,
    pub is_known_contact: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_source: Option<FrontendWotNameSource>,
    pub distance: u8,
    pub trust_level: u8,
}
