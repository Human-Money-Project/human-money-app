// src/hooks/useStandardUnits.ts
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { standardsService } from '../services/standardsService';
import { APP_EVENTS, useAppEvent } from '../utils/appEvents';
import { parseStandardInfo, type ParsedStandardRecord } from './useParsedStandards';
import { formatDisplayCurrencyForAmount } from '../utils/standardI18n';

let inFlightLoad: Promise<ParsedStandardRecord[]> | null = null;
let cachedRecords: ParsedStandardRecord[] | null = null;
let cacheVersion = 0;

function invalidateStandardsCache(): void {
    cacheVersion += 1;
    cachedRecords = null;
    inFlightLoad = null;
}

/**
 * Loads installed voucher standards with in-flight IPC deduplication and a settled
 * module-level cache invalidated on `STANDARDS_UPDATED`, exposing a singular/plural
 * display-unit formatter that keeps `displayCurrency` untouched as fallback/backend key.
 */
function loadParsedStandardsShared(forceRefresh = false): Promise<ParsedStandardRecord[]> {
    if (!forceRefresh && cachedRecords) {
        return Promise.resolve(cachedRecords);
    }
    if (!forceRefresh && inFlightLoad) {
        return inFlightLoad;
    }
    if (typeof standardsService?.getStandards !== 'function') {
        return Promise.resolve([]);
    }
    const reqVersion = cacheVersion;
    const req = Promise.resolve(standardsService.getStandards())
        .then((list) => {
            const parsed = Array.isArray(list) ? list.filter(Boolean).map(parseStandardInfo) : [];
            if (reqVersion === cacheVersion) {
                cachedRecords = parsed;
                return parsed;
            }
            return cachedRecords ?? inFlightLoad ?? parsed;
        })
        .catch(() => cachedRecords ?? [])
        .finally(() => {
            if (inFlightLoad === req) {
                inFlightLoad = null;
            }
        });
    inFlightLoad = req;
    return req;
}

export function useStandardUnits() {
    const { i18n } = useTranslation();
    const [records, setRecords] = useState<ParsedStandardRecord[]>(() => cachedRecords ?? []);
    const mountedRef = useRef(true);
    const loadSeqRef = useRef(0);

    useEffect(() => {
        mountedRef.current = true;
        return () => {
            mountedRef.current = false;
            loadSeqRef.current += 1;
        };
    }, []);

    const refresh = useCallback((forceRefresh = false) => {
        const seq = ++loadSeqRef.current;
        void loadParsedStandardsShared(forceRefresh).then((loaded) => {
            if (mountedRef.current && loadSeqRef.current === seq) {
                setRecords(loaded);
            }
        });
    }, []);

    useEffect(() => {
        refresh(false);
    }, [refresh]);

    useAppEvent(APP_EVENTS.STANDARDS_UPDATED, () => {
        invalidateStandardsCache();
        refresh(true);
    });

    const formatUnit = useCallback(
        (
            displayCurrency: string,
            amount: string | number | null | undefined,
            opts?: { standardUuid?: string | null; standardName?: string | null; isTestVoucher?: boolean },
        ): string => {
            if (records.length === 0) return displayCurrency;
            const bareCurrency = displayCurrency.trim().replace(/^TEST-/i, '').toLowerCase();
            const matchByUnit = () => {
                if (!bareCurrency) return undefined;
                const candidates = records.filter((r) =>
                    Object.values(r.i18nUnits).some(
                        (u) =>
                            u.unitSingular?.trim().toLowerCase() === bareCurrency ||
                            u.unitPlural?.trim().toLowerCase() === bareCurrency,
                    ),
                );
                return candidates.length === 1 ? candidates[0] : undefined;
            };
            const match =
                (opts?.standardUuid
                    ? records.find((r) => r.uuid === opts.standardUuid || r.id === opts.standardUuid)
                    : undefined) ??
                (opts?.standardName
                    ? records.find((r) => r.name === opts.standardName || r.displayName === opts.standardName)
                    : undefined) ??
                (!opts?.standardUuid && !opts?.standardName ? matchByUnit() : undefined);
            if (!match || Object.keys(match.i18nUnits).length === 0) {
                return displayCurrency;
            }
            return formatDisplayCurrencyForAmount(
                displayCurrency,
                amount,
                match.i18nUnits,
                i18n.language,
                Boolean(opts?.isTestVoucher),
            );
        },
        [records, i18n.language],
    );

    return { formatUnit, standards: records };
}
