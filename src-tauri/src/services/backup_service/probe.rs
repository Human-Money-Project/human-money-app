use super::*;
use crate::{
    models::{
        FrontendBackupInspectionDto, MnemonicLanguage, RemoteSealProbeDto, ResolvedSyncTargetDto,
        RestoreProbeProgressDto, SyncBackupProbeResultDto,
    },
    services::fs_helpers::{cleanup_stale_tmp_restore_files, write_file_atomic},
    AppState,
};
use human_money_core::Wallet;
use tauri::Emitter;

const RESTORE_PROBE_PROGRESS_EVENT: &str = "humoco://restore-probe-progress";

struct SyncCandidateTask {
    read_url: String,
    pubkey_hex: String,
    kind: String,
    fallback_target: Option<ResolvedSyncTargetDto>,
}

struct ServerProbeGroup {
    server_url: String,
    candidates: Vec<SyncCandidateTask>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PastedSyncInput {
    pub(crate) write_url: Option<String>,
    pub(crate) read_url: Option<String>,
    pub(crate) drop_pub: Option<String>,
    pub(crate) slot_id: Option<String>,
    pub(crate) register_url: Option<String>,
    #[serde(default)]
    pub(crate) is_public_slot: Option<bool>,
}

struct CollectedProbeCandidates {
    resolved_sync_targets: Vec<ResolvedSyncTargetDto>,
    server_groups: Vec<ServerProbeGroup>,
    errors: Vec<String>,
}

fn push_group_candidate(
    group: &mut ServerProbeGroup,
    read_url: String,
    pubkey_hex: String,
    kind: &str,
    fallback_target: Option<ResolvedSyncTargetDto>,
) {
    if !read_url.is_empty()
        && !group
            .candidates
            .iter()
            .any(|t| t.read_url == read_url && t.pubkey_hex == pubkey_hex)
    {
        group.candidates.push(SyncCandidateTask {
            read_url,
            pubkey_hex,
            kind: kind.to_string(),
            fallback_target,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_probe_progress(
    app: Option<&tauri::AppHandle>,
    stage: &str,
    server_index: usize,
    server_total: usize,
    server_url: &str,
    bytes_downloaded: u64,
    total_bytes: Option<u64>,
    resumed: bool,
) {
    if let Some(handle) = app {
        let _ = handle.emit(
            RESTORE_PROBE_PROGRESS_EVENT,
            RestoreProbeProgressDto {
                stage: stage.to_string(),
                server_index,
                server_total,
                server_url: server_url.to_string(),
                bytes_downloaded,
                total_bytes,
                resumed,
            },
        );
    }
}

fn parse_pasted_sync_input(trimmed: &str) -> PastedSyncInput {
    if trimmed.starts_with('{') {
        if let Ok(mut parsed) = serde_json::from_str::<PastedSyncInput>(trimmed) {
            let clean = |v: Option<String>| {
                v.and_then(|s| {
                    let t = s.trim();
                    (!t.is_empty()).then(|| t.to_string())
                })
            };
            parsed.write_url = clean(parsed.write_url);
            parsed.read_url = clean(parsed.read_url);
            parsed.drop_pub = clean(parsed.drop_pub);
            parsed.slot_id = clean(parsed.slot_id);
            parsed.register_url = clean(parsed.register_url);
            return parsed;
        }
    }
    PastedSyncInput {
        write_url: Some(trimmed.to_string()),
        ..Default::default()
    }
}

async fn expand_json_sync_list_inputs(
    inputs: Vec<PastedSyncInput>,
    probe_client: &reqwest::Client,
) -> (Vec<PastedSyncInput>, Vec<String>) {
    let mut expanded: Vec<PastedSyncInput> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for pasted in inputs {
        let Some(raw_url) = pasted
            .write_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            expanded.push(pasted);
            continue;
        };
        if !crate::services::update_service::is_json_list_url(raw_url) {
            expanded.push(pasted);
            continue;
        }
        let normalized_list_url = if !raw_url.contains("://") {
            format!("https://{}", raw_url)
        } else {
            raw_url.to_string()
        };
        if let Err(e) = crate::sync_client::validate_sync_url(&normalized_list_url) {
            errors.push(format!("{}: {}", normalized_list_url, e));
            continue;
        }
        let bytes = match crate::sync_client::fetch_bounded_json_list_bytes(
            probe_client,
            &normalized_list_url,
        )
        .await
        {
            Ok(b) => b,
            Err(e) => {
                errors.push(format!("{}: {}", normalized_list_url, e));
                continue;
            }
        };
        let parsed =
            match crate::services::sync_engine::starter_sync::parse_sync_list_json_bytes(&bytes) {
                Ok(p) => p,
                Err(e) => {
                    errors.push(format!("{}: {}", normalized_list_url, e.message));
                    continue;
                }
            };
        for server_url in parsed.servers {
            if expanded.len() >= MAX_PROBE_SYNC_INPUTS {
                break;
            }
            if expanded
                .iter()
                .any(|existing| existing.write_url.as_deref() == Some(server_url.as_str()))
            {
                continue;
            }
            expanded.push(PastedSyncInput {
                write_url: Some(server_url),
                ..Default::default()
            });
        }
    }

    (expanded, errors)
}

async fn collect_sync_probe_candidates(
    non_empty_inputs: Vec<PastedSyncInput>,
    my_ed_sk: &ed25519_dalek::SigningKey,
    master_seed: &[u8; 32],
) -> CollectedProbeCandidates {
    let probe_client = crate::sync_client::create_sync_probe_client();
    let (expanded_inputs, mut list_errors) =
        expand_json_sync_list_inputs(non_empty_inputs, &probe_client).await;
    let mut collected = CollectedProbeCandidates {
        resolved_sync_targets: Vec::new(),
        server_groups: Vec::new(),
        errors: Vec::new(),
    };
    collected.errors.append(&mut list_errors);

    for pasted in expanded_inputs {
        let Some(raw_url) = pasted
            .write_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            collected
                .errors
                .push("Sync-Dienst-Adresse fehlt".to_string());
            continue;
        };
        let canonical_write_url = match humoco_market::canonicalize_write_url(raw_url) {
            Ok(u) => u,
            Err(e) => {
                collected.errors.push(e.to_string());
                continue;
            }
        };

        let mut group = ServerProbeGroup {
            server_url: canonical_write_url.clone(),
            candidates: Vec::new(),
        };

        let push_public = |g: &mut ServerProbeGroup,
                           read_url: &str,
                           d_pub: &str,
                           kind: &str,
                           fb: Option<ResolvedSyncTargetDto>| {
            if let Ok((_r_sk, _r_vk, r_hex)) =
                humoco_market::derive_public_drop_keypair(master_seed, d_pub)
            {
                push_group_candidate(g, read_url.to_string(), r_hex, kind, fb);
            }
        };
        let push_stealth = |g: &mut ServerProbeGroup,
                            read_url: &str,
                            d_pub: &str,
                            kind: &str,
                            fb: Option<ResolvedSyncTargetDto>| {
            if let Ok(stealth_pk) = humoco_market::derive_member_stealth_pubkey(my_ed_sk, d_pub) {
                push_group_candidate(g, read_url.to_string(), stealth_pk, kind, fb);
            }
        };
        let push_own = |g: &mut ServerProbeGroup,
                        info_read_url: &str,
                        fb: Option<ResolvedSyncTargetDto>| {
            let own_data_dir = humoco_market::derive_drop_data_dir(master_seed, 0);
            let origin_dir = canonical_write_url
                .rsplit_once('/')
                .map(|(b, _)| b)
                .unwrap_or(&canonical_write_url);
            let own_read_url = format!("{}/{}", origin_dir.trim_end_matches('/'), own_data_dir);
            let (admin_sk, admin_vk, _) = humoco_market::derive_drop_admin_keypair(master_seed, 0);
            if let Ok(own_stealth) =
                humoco_market::derive_member_stealth_pubkey_admin(&admin_sk, &admin_vk)
            {
                push_group_candidate(g, own_read_url, own_stealth.clone(), "own", fb.clone());
                push_group_candidate(g, info_read_url.to_string(), own_stealth, "own", fb);
            }
        };

        match crate::sync_client::fetch_sync_info(&probe_client, &canonical_write_url).await {
            Ok(info) => {
                let sanitized_register_url = info
                    .register_url
                    .clone()
                    .filter(|u| crate::sync_client::validate_sync_url(u).is_ok());
                let target = ResolvedSyncTargetDto {
                    write_url: canonical_write_url.clone(),
                    read_url: info.read_url.clone(),
                    drop_pub: info.drop_pub.clone(),
                    register_url: sanitized_register_url,
                };
                if !collected
                    .resolved_sync_targets
                    .iter()
                    .any(|t| t.write_url == target.write_url)
                {
                    collected.resolved_sync_targets.push(target.clone());
                }

                let rotated_pub = pasted
                    .drop_pub
                    .as_deref()
                    .filter(|d| !d.is_empty() && *d != info.drop_pub.as_str());

                // Order candidate keys per server using the Emergency Kit's 1-bit hint when known
                // so the very first HTTP GET hits the right slot with zero wasted 404s.
                if pasted.is_public_slot == Some(true) {
                    push_public(&mut group, &info.read_url, &info.drop_pub, "public", None);
                    if let Some(d_pub) = rotated_pub {
                        push_public(&mut group, &info.read_url, d_pub, "public_grace", None);
                    }
                    push_stealth(&mut group, &info.read_url, &info.drop_pub, "stealth", None);
                    if let Some(d_pub) = rotated_pub {
                        push_stealth(&mut group, &info.read_url, d_pub, "grace", None);
                        if let Some(ref p_read) = pasted.read_url {
                            push_stealth(&mut group, p_read, d_pub, "grace", None);
                        }
                    }
                    push_own(&mut group, &info.read_url, None);
                } else {
                    push_stealth(&mut group, &info.read_url, &info.drop_pub, "stealth", None);
                    if let Some(d_pub) = rotated_pub {
                        push_stealth(&mut group, &info.read_url, d_pub, "grace", None);
                        if let Some(ref p_read) = pasted.read_url {
                            push_stealth(&mut group, p_read, d_pub, "grace", None);
                        }
                    }
                    if pasted.is_public_slot == Some(false) {
                        push_own(&mut group, &info.read_url, None);
                        push_public(&mut group, &info.read_url, &info.drop_pub, "public", None);
                        if let Some(d_pub) = rotated_pub {
                            push_public(&mut group, &info.read_url, d_pub, "public_grace", None);
                        }
                    } else {
                        push_public(&mut group, &info.read_url, &info.drop_pub, "public", None);
                        if let Some(d_pub) = rotated_pub {
                            push_public(&mut group, &info.read_url, d_pub, "public_grace", None);
                        }
                        if let Some(ref sid) = pasted.slot_id {
                            let base_pk = humoco_market::parse_ed25519_pubkey_hex64(sid)
                                .map(hex::encode)
                                .unwrap_or_else(|_| sid.clone());
                            push_group_candidate(
                                &mut group,
                                info.read_url.clone(),
                                base_pk.clone(),
                                "slot_id",
                                None,
                            );
                            if let Some(ref p_read) = pasted.read_url {
                                push_group_candidate(
                                    &mut group,
                                    p_read.clone(),
                                    base_pk,
                                    "slot_id",
                                    None,
                                );
                            }
                        }
                        push_own(&mut group, &info.read_url, None);
                    }
                }
            }
            Err(info_err) => {
                if let (Some(r_url), Some(d_pub)) = (pasted.read_url, pasted.drop_pub) {
                    let sanitized_pasted_register_url = pasted
                        .register_url
                        .filter(|u| crate::sync_client::validate_sync_url(u).is_ok());
                    let fallback_target = ResolvedSyncTargetDto {
                        write_url: canonical_write_url.clone(),
                        read_url: r_url.clone(),
                        drop_pub: d_pub.clone(),
                        register_url: sanitized_pasted_register_url,
                    };
                    if pasted.is_public_slot == Some(true) {
                        push_public(
                            &mut group,
                            &r_url,
                            &d_pub,
                            "public",
                            Some(fallback_target.clone()),
                        );
                        push_stealth(
                            &mut group,
                            &r_url,
                            &d_pub,
                            "stealth",
                            Some(fallback_target.clone()),
                        );
                    } else {
                        push_stealth(
                            &mut group,
                            &r_url,
                            &d_pub,
                            "stealth",
                            Some(fallback_target.clone()),
                        );
                        push_public(
                            &mut group,
                            &r_url,
                            &d_pub,
                            "public",
                            Some(fallback_target.clone()),
                        );
                    }
                    if let Some(ref sid) = pasted.slot_id {
                        let base_pk = humoco_market::parse_ed25519_pubkey_hex64(sid)
                            .map(hex::encode)
                            .unwrap_or_else(|_| sid.clone());
                        push_group_candidate(
                            &mut group,
                            r_url,
                            base_pk,
                            "slot_id",
                            Some(fallback_target),
                        );
                    }
                }
                collected
                    .errors
                    .push(format!("{}: {}", canonical_write_url, info_err));
            }
        }

        if !group.candidates.is_empty() {
            collected.server_groups.push(group);
        }
    }

    collected
}

type DownloadedBackupCandidate = (Vec<u8>, String, String, Option<ResolvedSyncTargetDto>);

struct DownloadOutcomeSummary {
    downloaded: Vec<DownloadedBackupCandidate>,
    future_format_errors: Vec<String>,
    transient_errors: Vec<String>,
    corrupt_errors: Vec<String>,
}

/// Probes each server sequentially (max in-flight == 1) with resumable streaming,
/// cross-mirror `If-None-Match` (`304`) base deduplication, per-server short-circuit on
/// first valid backup, and honest tracking of transient failures (429/5xx/timeouts).
async fn download_backup_candidates_sequential(
    server_groups: Vec<ServerProbeGroup>,
    master_seed: &[u8; 32],
    app: Option<&tauri::AppHandle>,
) -> DownloadOutcomeSummary {
    let fetch_client = crate::sync_client::create_sync_download_client();
    let total_servers = server_groups.len();
    let mut downloaded = Vec::new();
    let mut future_format_errors = Vec::new();
    let mut transient_errors = Vec::new();
    let mut corrupt_errors = Vec::new();
    let mut seen_bases: HashMap<String, Vec<u8>> = HashMap::new();

    for (idx, group) in server_groups.into_iter().enumerate() {
        let server_index = idx + 1;
        emit_probe_progress(
            app,
            "connecting",
            server_index,
            total_servers,
            &group.server_url,
            0,
            None,
            false,
        );

        for task in group.candidates {
            let (outcome, base_entry) = super::fetch_backup_pair_resumable(
                &fetch_client,
                &task.read_url,
                &task.pubkey_hex,
                master_seed,
                None,
                Some(&seen_bases),
                |stage, prog| {
                    emit_probe_progress(
                        app,
                        stage,
                        server_index,
                        total_servers,
                        &group.server_url,
                        prog.bytes_received,
                        prog.total_bytes,
                        prog.resumed,
                    );
                },
            )
            .await;

            match outcome {
                super::RemoteBackupFetchOutcome::Ready(container) => {
                    if let Some((sha, raw_bytes)) = base_entry {
                        seen_bases.entry(sha).or_insert(raw_bytes);
                    }
                    if let Ok(bytes) = serde_json::to_vec(&container) {
                        downloaded.push((bytes, task.kind, task.read_url, task.fallback_target));
                        // Per-server short-circuit: valid backup found, skip fallback keys on this server.
                        break;
                    }
                }
                super::RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                    base,
                    delta_error,
                    is_base_mismatch: _,
                } => {
                    if let Some((sha, raw_bytes)) = base_entry {
                        seen_bases.entry(sha).or_insert(raw_bytes);
                    }
                    // Retry once without cached ETag in case base/delta rotated mid-flight.
                    let (retry_outcome, retry_entry) = super::fetch_backup_pair_resumable(
                        &fetch_client,
                        &task.read_url,
                        &task.pubkey_hex,
                        master_seed,
                        None,
                        None,
                        |stage, prog| {
                            emit_probe_progress(
                                app,
                                stage,
                                server_index,
                                total_servers,
                                &group.server_url,
                                prog.bytes_received,
                                prog.total_bytes,
                                prog.resumed,
                            );
                        },
                    )
                    .await;
                    let chosen_base = match retry_outcome {
                        super::RemoteBackupFetchOutcome::Ready(fresh_container) => {
                            if let Some((sha, raw_bytes)) = retry_entry {
                                seen_bases.entry(sha).or_insert(raw_bytes);
                            }
                            Some(fresh_container)
                        }
                        super::RemoteBackupFetchOutcome::BaseReadyWithUnreadableDelta {
                            base: retry_base,
                            delta_error: retry_err,
                            ..
                        } => {
                            if let Some((sha, raw_bytes)) = retry_entry {
                                seen_bases.entry(sha).or_insert(raw_bytes);
                            }
                            log::warn!(
                                "Restoring valid base backup from {} after retry while ignoring unreadable/orphaned backup_delta: {}",
                                task.read_url,
                                retry_err
                            );
                            Some(retry_base)
                        }
                        super::RemoteBackupFetchOutcome::TransientFailure(msg) => {
                            transient_errors.push(format!("{}: {}", group.server_url, msg));
                            None
                        }
                        super::RemoteBackupFetchOutcome::UnsupportedFutureFormat(msg) => {
                            future_format_errors.push(msg);
                            break;
                        }
                        super::RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(msg) => {
                            corrupt_errors.push(format!("{}: {}", group.server_url, msg));
                            None
                        }
                        super::RemoteBackupFetchOutcome::NotFound => {
                            log::warn!(
                                "Backup vanished on retry from {} (initial delta error: {})",
                                task.read_url,
                                delta_error
                            );
                            None
                        }
                    };
                    if let Some(container) = chosen_base {
                        if let Ok(bytes) = serde_json::to_vec(&container) {
                            downloaded.push((
                                bytes,
                                task.kind,
                                task.read_url,
                                task.fallback_target,
                            ));
                            break;
                        }
                    } else {
                        let _ = base;
                    }
                }
                super::RemoteBackupFetchOutcome::NotFound => {
                    // Genuine 404 — try next candidate key on this server.
                }
                super::RemoteBackupFetchOutcome::UnsupportedFutureFormat(msg) => {
                    future_format_errors.push(msg);
                    break;
                }
                super::RemoteBackupFetchOutcome::UnreadableLegacyOrCorrupt(msg) => {
                    corrupt_errors.push(format!("{}: {}", group.server_url, msg));
                }
                super::RemoteBackupFetchOutcome::TransientFailure(msg) => {
                    transient_errors.push(format!("{}: {}", group.server_url, msg));
                }
            }
        }
    }

    DownloadOutcomeSummary {
        downloaded,
        future_format_errors,
        transient_errors,
        corrupt_errors,
    }
}

/// Cheap 16-KiB `seal` pre-check inspecting all candidate targets and returning the highest
/// cryptographically valid remote `WalletSeal` matching `identity`.
fn remote_seal_requires_takeover_confirmation(
    remote: &human_money_core::models::seal::WalletSeal,
    inspection: &FrontendBackupInspectionDto,
) -> bool {
    let remote_epoch = u64::from(remote.payload.epoch);
    if remote_epoch > inspection.epoch {
        return true;
    }
    if remote_epoch == inspection.epoch {
        if inspection
            .seal_instance_id
            .as_deref()
            .is_some_and(|inst| inst != remote.payload.instance_id)
        {
            return true;
        }
        if remote.payload.tx_nonce > inspection.tx_nonce {
            return true;
        }
        if remote.payload.tx_nonce == inspection.tx_nonce {
            if let (Some(backup_hash), Ok(remote_hash)) =
                (inspection.seal_hash.as_deref(), remote.compute_hash())
            {
                return backup_hash != remote_hash;
            }
            return remote.payload.timestamp != inspection.seal_timestamp;
        }
    }
    false
}

async fn inspect_highest_remote_seal(
    seal_targets: &[(String, String)],
    identity: &human_money_core::UserIdentity,
) -> Option<human_money_core::models::seal::WalletSeal> {
    let client = crate::sync_client::create_sync_probe_client();
    let mut seen = std::collections::HashSet::new();
    let mut best: Option<human_money_core::models::seal::WalletSeal> = None;
    for (read_url, pubkey_hex) in seal_targets {
        if !seen.insert((read_url.as_str(), pubkey_hex.as_str())) {
            continue;
        }
        if let Ok(crate::sync_client::SlotFetchResult::Modified { bytes, .. }) =
            crate::sync_client::get_slot_bounded(
                &client,
                read_url,
                pubkey_hex,
                "seal",
                None,
                human_money_core::models::seal::SEAL_CHANNEL_PADDED_BYTES,
            )
            .await
        {
            if let Ok(env) =
                human_money_core::models::seal::decrypt_seal_sync_envelope(identity, &bytes)
            {
                let valid = env.seal.payload.user_id == identity.user_id
                    && matches!(
                        env.seal.verify_integrity(
                            &identity.user_id,
                            &identity.user_id,
                            &env.seal.payload.instance_id,
                        ),
                        Ok(human_money_core::models::seal::SealValidationResult::Valid)
                    );
                if valid {
                    let pos = (env.seal.payload.epoch, env.seal.payload.tx_nonce);
                    let replace = best
                        .as_ref()
                        .is_none_or(|cur| pos > (cur.payload.epoch, cur.payload.tx_nonce));
                    if replace {
                        best = Some(env.seal);
                    }
                }
            }
        }
    }
    best
}

type StagedProbeCandidate = (
    PathBuf,
    FrontendBackupInspectionDto,
    String,
    String,
    Option<ResolvedSyncTargetDto>,
);

async fn stage_and_select_best_backup_candidate(
    state: &AppState,
    start_generation: u64,
    tmp_restore_dir: &Path,
    downloaded: Vec<(Vec<u8>, String, String, Option<ResolvedSyncTargetDto>)>,
    credentials: &BackupRestoreCredentials<'_>,
    inspect_ctx: (
        &Path,
        &human_money_core::UserIdentity,
        &HashMap<String, Option<String>>,
    ),
) -> Result<(Option<StagedProbeCandidate>, Vec<String>), FrontendError> {
    let (wallet_data_dir, identity, user_ids) = inspect_ctx;
    let mut inspected_candidates: Vec<StagedProbeCandidate> = Vec::new();
    let mut inspect_errors: Vec<String> = Vec::new();

    if !state.is_generation_current(start_generation) {
        return Err(FrontendError::from(
            "Wallet session changed while probing remote sync backups".to_string(),
        ));
    }

    for (unpadded, kind, source_url, fallback_target) in downloaded {
        let staged_file_name = format!("sync_restore_{}.hmcbackup", uuid::Uuid::new_v4());
        let staged_path = tmp_restore_dir.join(staged_file_name);
        if let Err(e) = write_file_atomic(&staged_path, &unpadded) {
            inspect_errors.push(format!("Staging failed for {}: {}", source_url, e.message));
            continue;
        }
        if !state.is_generation_current(start_generation) {
            let _ = fs::remove_file(&staged_path);
            for (other_path, _, _, _, _) in inspected_candidates {
                let _ = fs::remove_file(other_path);
            }
            return Err(FrontendError::from(
                "Wallet session changed while inspecting downloaded backups".to_string(),
            ));
        }
        let service = match state.lock_service() {
            Ok(s) => s,
            Err(err) => {
                let _ = fs::remove_file(&staged_path);
                for (other_path, _, _, _, _) in inspected_candidates {
                    let _ = fs::remove_file(other_path);
                }
                return Err(err);
            }
        };
        match inspect_backup_with_collision_impl(
            &staged_path,
            credentials,
            &service,
            Some(wallet_data_dir),
            Some(identity),
            user_ids,
        ) {
            Ok(inspection) => {
                inspected_candidates.push((
                    staged_path,
                    inspection,
                    kind,
                    source_url,
                    fallback_target,
                ));
            }
            Err(e) => {
                inspect_errors.push(format!(
                    "Inspection failed for {}: {}",
                    source_url, e.message
                ));
                let _ = fs::remove_file(&staged_path);
            }
        }
    }

    if inspected_candidates.is_empty() {
        return Ok((None, inspect_errors));
    }

    inspected_candidates.sort_by(|a, b| (b.1.epoch, b.1.tx_nonce).cmp(&(a.1.epoch, a.1.tx_nonce)));
    let winner = inspected_candidates.remove(0);
    for (other_path, _, _, _, _) in inspected_candidates {
        let _ = fs::remove_file(other_path);
    }
    Ok((Some(winner), inspect_errors))
}

pub(crate) fn parse_sync_inputs(sync_inputs: Vec<String>) -> Vec<PastedSyncInput> {
    sync_inputs
        .into_iter()
        .flat_map(|raw| {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Vec::new()
            } else if trimmed.starts_with('{') {
                vec![trimmed]
            } else {
                trimmed
                    .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
        })
        .map(|s| parse_pasted_sync_input(&s))
        .collect()
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_sync_backup_impl(
    sync_inputs: Vec<String>,
    mnemonic: String,
    passphrase: Option<String>,
    language: Option<MnemonicLanguage>,
    wallet_data_dir: &Path,
    tmp_restore_dir: &Path,
    state: &AppState,
) -> Result<SyncBackupProbeResultDto, FrontendError> {
    let parsed_inputs = parse_sync_inputs(sync_inputs);
    probe_sync_backup_from_inputs_with_app(
        parsed_inputs,
        mnemonic,
        passphrase,
        language,
        wallet_data_dir,
        tmp_restore_dir,
        state,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_sync_backup_from_inputs(
    parsed_inputs: Vec<PastedSyncInput>,
    mnemonic: String,
    passphrase: Option<String>,
    language: Option<MnemonicLanguage>,
    wallet_data_dir: &Path,
    tmp_restore_dir: &Path,
    state: &AppState,
) -> Result<SyncBackupProbeResultDto, FrontendError> {
    probe_sync_backup_from_inputs_with_app(
        parsed_inputs,
        mnemonic,
        passphrase,
        language,
        wallet_data_dir,
        tmp_restore_dir,
        state,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn probe_sync_backup_from_inputs_with_app(
    parsed_inputs: Vec<PastedSyncInput>,
    mnemonic: String,
    passphrase: Option<String>,
    language: Option<MnemonicLanguage>,
    wallet_data_dir: &Path,
    tmp_restore_dir: &Path,
    state: &AppState,
    app: Option<&tauri::AppHandle>,
) -> Result<SyncBackupProbeResultDto, FrontendError> {
    if parsed_inputs.is_empty() {
        return Err(FrontendError::from(
            "Sync-Dienst-Adresse darf nicht leer sein".to_string(),
        ));
    }
    if parsed_inputs.len() > MAX_PROBE_SYNC_INPUTS {
        return Err(FrontendError::from(format!(
            "Too many sync inputs ({} > maximum {})",
            parsed_inputs.len(),
            MAX_PROBE_SYNC_INPUTS
        )));
    }

    let start_generation = state.current_session_generation();
    let lang_enum = language.unwrap_or(MnemonicLanguage::English);
    let core_lang: human_money_core::MnemonicLanguage = lang_enum.into();
    let (_, identity) = Wallet::new_from_mnemonic(
        &mnemonic,
        passphrase.as_deref().filter(|p| !p.is_empty()),
        core_lang,
        "probe".to_string(),
        false,
    )
    .map_err(FrontendError::from)?;

    let my_ed_sk = identity.signing_key.clone();
    let master_seed = zeroize::Zeroizing::new(my_ed_sk.to_bytes());
    let user_ids = user_ids_from_metadata_dir(wallet_data_dir);
    let local_collision = {
        let service = state.lock_service()?;
        find_local_profile_collision_impl(
            wallet_data_dir,
            &service,
            &identity.user_id,
            Some(&identity),
            &user_ids,
        )
    };

    let collected = collect_sync_probe_candidates(parsed_inputs, &my_ed_sk, &master_seed).await;
    let mut resolved_sync_targets = collected.resolved_sync_targets;
    let mut errors = collected.errors;
    let seal_targets: Vec<(String, String)> = collected
        .server_groups
        .iter()
        .flat_map(|g| {
            g.candidates
                .iter()
                .map(|t| (t.read_url.clone(), t.pubkey_hex.clone()))
        })
        .collect();
    let dl_summary =
        download_backup_candidates_sequential(collected.server_groups, &master_seed, app).await;
    let downloaded = dl_summary.downloaded;
    let future_format_errors = dl_summary.future_format_errors;
    errors.extend(dl_summary.transient_errors);
    errors.extend(dl_summary.corrupt_errors);

    cleanup_stale_tmp_restore_files(tmp_restore_dir);
    fs::create_dir_all(tmp_restore_dir).map_err(|e| FrontendError::from(e.to_string()))?;

    let credentials = BackupRestoreCredentials::Mnemonic {
        phrase: &mnemonic,
        passphrase: passphrase.as_deref().filter(|p| !p.is_empty()),
        language: core_lang,
    };

    if !downloaded.is_empty() {
        emit_probe_progress(app, "inspecting", 0, 0, "", 0, None, false);
    }
    let (best_opt, inspect_errors) = stage_and_select_best_backup_candidate(
        state,
        start_generation,
        tmp_restore_dir,
        downloaded,
        &credentials,
        (wallet_data_dir, &identity, &user_ids),
    )
    .await?;
    errors.extend(inspect_errors);

    if let Some((best_path, best_inspection, best_kind, best_source, fallback_target)) = best_opt {
        if let Some(ft) = fallback_target {
            if !resolved_sync_targets
                .iter()
                .any(|t| t.write_url == ft.write_url)
            {
                resolved_sync_targets.push(ft);
            }
        }

        let highest_remote_seal = inspect_highest_remote_seal(&seal_targets, &identity).await;
        let remote_seal_info = highest_remote_seal.as_ref().map(|remote| {
            let requires_takeover_confirmation =
                remote_seal_requires_takeover_confirmation(remote, &best_inspection);
            RemoteSealProbeDto {
                epoch: remote.payload.epoch,
                tx_nonce: remote.payload.tx_nonce,
                requires_takeover_confirmation,
            }
        });

        return Ok(SyncBackupProbeResultDto {
            status: "found".to_string(),
            staged_path: Some(best_path.to_string_lossy().to_string()),
            matched_key_kind: Some(best_kind),
            source_url: Some(best_source),
            inspection: Some(best_inspection),
            user_id: identity.user_id.clone(),
            local_collision,
            resolved_sync_targets,
            error: None,
            active_remote_seal: highest_remote_seal.is_some(),
            remote_seal_info,
        });
    }

    if !future_format_errors.is_empty() {
        return Err(FrontendError::from(future_format_errors.join(" | ")));
    }

    if !resolved_sync_targets.is_empty() && errors.is_empty() {
        let highest_remote_seal = inspect_highest_remote_seal(&seal_targets, &identity).await;
        let remote_seal_info = highest_remote_seal.as_ref().map(|remote| RemoteSealProbeDto {
            epoch: remote.payload.epoch,
            tx_nonce: remote.payload.tx_nonce,
            requires_takeover_confirmation: true,
        });
        return Ok(SyncBackupProbeResultDto {
            status: "not_found".to_string(),
            staged_path: None,
            matched_key_kind: None,
            source_url: None,
            inspection: None,
            user_id: identity.user_id.clone(),
            local_collision,
            resolved_sync_targets,
            error: None,
            active_remote_seal: highest_remote_seal.is_some(),
            remote_seal_info,
        });
    }

    Ok(SyncBackupProbeResultDto {
        status: "unreachable".to_string(),
        staged_path: None,
        matched_key_kind: None,
        source_url: None,
        inspection: None,
        user_id: identity.user_id.clone(),
        local_collision,
        resolved_sync_targets,
        error: Some(if errors.is_empty() {
            "Sync-Dienst konnte nicht erreicht werden.".to_string()
        } else {
            errors.join(" | ")
        }),
        active_remote_seal: false,
        remote_seal_info: None,
    })
}

pub(crate) async fn probe_sync_backup_for_app_impl(
    sync_inputs: Vec<String>,
    mnemonic: String,
    passphrase: Option<String>,
    language: Option<MnemonicLanguage>,
    state: &AppState,
    app: &tauri::AppHandle,
) -> Result<SyncBackupProbeResultDto, FrontendError> {
    let app_dir = resolve_app_data_dir(app)?;
    let wallet_data_dir = app_dir.join("wallet_data");
    let tmp_restore_dir = app_dir.join("tmp_restore");
    let parsed_inputs = parse_sync_inputs(sync_inputs);

    probe_sync_backup_from_inputs_with_app(
        parsed_inputs,
        mnemonic,
        passphrase,
        language,
        &wallet_data_dir,
        &tmp_restore_dir,
        state,
        Some(app),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_seal(epoch: u32, tx_nonce: u64, timestamp: &str) -> human_money_core::models::seal::WalletSeal {
        human_money_core::models::seal::WalletSeal {
            payload: human_money_core::models::seal::SealPayload {
                version: 1,
                user_id: "did:key:zAlice".to_string(),
                epoch,
                epoch_start_time: "2026-01-01T00:00:00Z".to_string(),
                tx_nonce,
                prev_seal_hash: "prev".to_string(),
                state_hash: "state".to_string(),
                timestamp: timestamp.to_string(),
                instance_id: "dev-a".to_string(),
            },
            signature: "sig".to_string(),
        }
    }

    fn mk_inspection(epoch: u64, tx_nonce: u64, seal_timestamp: &str) -> FrontendBackupInspectionDto {
        FrontendBackupInspectionDto {
            profile_name: "Alice".to_string(),
            user_id: "did:key:zAlice".to_string(),
            epoch,
            tx_nonce,
            seal_timestamp: seal_timestamp.to_string(),
            seal_hash: None,
            seal_instance_id: None,
            blob_count: 1,
            custom_standard_count: 0,
            protection_mode: "mnemonic".to_string(),
            local_collision: None,
        }
    }

    #[test]
    fn remote_seal_requires_takeover_confirmation_covers_sync_ahead_and_same_nonce_fork() {
        let base = mk_inspection(1, 4, "2026-01-01T00:00:00Z");

        assert!(
            !remote_seal_requires_takeover_confirmation(&mk_seal(1, 4, "2026-01-01T00:00:00Z"), &base),
            "identical epoch/nonce/timestamp must not require takeover confirmation"
        );
        assert!(
            remote_seal_requires_takeover_confirmation(&mk_seal(2, 0, "2026-01-01T00:00:00Z"), &base),
            "higher remote epoch must require takeover confirmation"
        );
        assert!(
            remote_seal_requires_takeover_confirmation(&mk_seal(1, 5, "2026-01-01T00:00:00Z"), &base),
            "same epoch with higher remote nonce must require takeover confirmation"
        );
        assert!(
            remote_seal_requires_takeover_confirmation(&mk_seal(1, 4, "2026-01-01T00:00:05Z"), &base),
            "same epoch and nonce with divergent timestamp (fork) must require takeover confirmation"
        );
        assert!(
            !remote_seal_requires_takeover_confirmation(&mk_seal(0, 99, "2026-01-01T00:00:00Z"), &base),
            "older remote epoch must not require takeover confirmation"
        );
    }

    #[test]
    fn remote_seal_requires_takeover_confirmation_detects_hash_and_instance_mismatch() {
        let mut base_seal = mk_seal(1, 4, "2026-01-01T00:00:00Z");
        let base_hash = base_seal.compute_hash().unwrap();
        let inspection = FrontendBackupInspectionDto {
            profile_name: "Alice".to_string(),
            user_id: "did:key:zAlice".to_string(),
            epoch: 1,
            tx_nonce: 4,
            seal_timestamp: "2026-01-01T00:00:00Z".to_string(),
            seal_hash: Some(base_hash),
            seal_instance_id: Some("dev-a".to_string()),
            blob_count: 1,
            custom_standard_count: 0,
            protection_mode: "mnemonic".to_string(),
            local_collision: None,
        };

        assert!(
            !remote_seal_requires_takeover_confirmation(&base_seal, &inspection),
            "identical seal hash and instance_id must not require takeover"
        );

        // Same epoch, nonce, timestamp, and instance_id — only state_hash differs.
        base_seal.payload.state_hash = "different-state".to_string();
        assert!(
            remote_seal_requires_takeover_confirmation(&base_seal, &inspection),
            "divergent seal_hash at identical timestamp/nonce must require takeover"
        );

        // Same epoch, even lower tx_nonce, but different instance_id -> would trigger clone lock.
        let mut foreign_seal = mk_seal(1, 2, "2026-01-01T00:00:00Z");
        foreign_seal.payload.instance_id = "dev-b".to_string();
        assert!(
            remote_seal_requires_takeover_confirmation(&foreign_seal, &inspection),
            "distinct instance_id in same epoch must require takeover confirmation"
        );
    }
}
