/**
 * Helper functions for handling bare `did:key:...` User IDs.
 */

const DID_KEY_PREFIX = "did:key:";

/**
 * Extracts a human-readable display name from a User ID (`did:key:zABC...` -> `zABC...`).
 */
export function extractDisplayName(userId: string): string {
    if (!userId) return "Unknown";

    if (userId.startsWith(DID_KEY_PREFIX)) {
        const key = userId.substring(DID_KEY_PREFIX.length);
        return key.substring(0, 8);
    }

    return userId;
}

/**
 * Formats a DID into its minimal collision-safe short form (`did:key:zABC...de3g` -> `did:…de3g`).
 * Uses the last 4 characters (base58: 11M+ combinations) so equal display names stay distinguishable
 * while never leaking the raw `did:key:` prefix.
 */
export function formatShortDid(userId: string): string {
    const trimmed = (userId || "").trim();
    if (!trimmed) return "";
    if (trimmed.length <= 10) return trimmed;
    return `did:…${trimmed.slice(-4)}`;
}

/**
 * Truncates a User ID for UI display (`did:key:zABC...de3g` -> `did:…de3g`).
 */
export function truncateUserId(userId: string): string {
    const trimmed = (userId || "").trim();
    if (!trimmed) return "";

    if (trimmed.startsWith("did:")) {
        return formatShortDid(trimmed);
    }

    if (trimmed.length > 20) {
        return `${trimmed.substring(0, 10)}...${trimmed.substring(trimmed.length - 6)}`;
    }

    return trimmed;
}

/**
 * Suggests a safe filename based on a User ID (`did:key:zABC...` -> `zABC1234`).
 */
export function suggestFilename(userId: string): string {
    if (!userId) return "transfer";

    if (userId.startsWith(DID_KEY_PREFIX)) {
        const key = userId.substring(DID_KEY_PREFIX.length);
        return key.substring(0, 8).replace(/[^a-z0-9_-]/gi, '_');
    }

    return "transfer";
}

/**
 * Builds a collision-resistant `.transfer` filename using seconds precision and an
 * optional short bundle ID prefix so repeated exports within one minute do not
 * trigger Android SAF `(1)` duplicate suffixes.
 */
export function buildTransferFilename(
    recipientId: string,
    timestamp: Date | string,
    bundleId?: string | null,
): string {
    const recipientName = suggestFilename(recipientId);
    const parsed = timestamp instanceof Date ? timestamp : new Date(timestamp);
    const effectiveDate = Number.isNaN(parsed.getTime()) ? new Date() : parsed;
    const dateTimePart = effectiveDate
        .toISOString()
        .substring(0, 19)
        .replace(/-/g, '')
        .replace('T', '_')
        .replace(/:/g, '');
    const cleanBundleId = (bundleId ?? '').replace(/[^a-zA-Z0-9]/g, '');
    const suffix = cleanBundleId ? `_${cleanBundleId.slice(0, 6)}` : '';
    return `${recipientName}_${dateTimePart}${suffix}.transfer`;
}

/**
 * Returns true when two User IDs match exactly after trimming.
 */
export function isExactSameUserId(a: string, b: string): boolean {
    const ta = (a || "").trim();
    const tb = (b || "").trim();
    return Boolean(ta && tb && ta === tb);
}

/**
 * Returns true when two User IDs refer to the same bare `did:key:...` identity.
 */
export function isSameIdentity(a?: string | null, b?: string | null): boolean {
    if (!a || !b) return false;
    return isExactSameUserId(a, b);
}

/**
 * Finds a matching contact by exact DID.
 */
export function findContactByDid<T extends { did: string }>(
    contacts: readonly T[],
    did?: string | null,
): T | undefined {
    const trimmed = (did || "").trim();
    if (!trimmed) return undefined;
    return contacts.find((c) => isExactSameUserId(c.did, trimmed));
}

/**
 * Looks up a value in a DID-keyed Map by exact DID.
 */
export function findByDidKey<V>(
    map: ReadonlyMap<string, V>,
    did?: string | null,
): V | undefined {
    const trimmed = (did || "").trim();
    if (!trimmed) return undefined;
    return map.get(trimmed);
}
