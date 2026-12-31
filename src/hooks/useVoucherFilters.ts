// src/hooks/useVoucherFilters.ts
import { useState, useMemo } from 'react';
import { VoucherSummary } from '../types';
import { isSameIdentity } from '../utils/userIdHelper';
import { isVoucherExpiringSoon, VOUCHER_EXPIRING_SOON_DAYS } from '../utils/walletEvents';

export type VoucherOriginFilter = 'all' | 'received' | 'own';
export type VoucherModeFilter = 'all' | 'real' | 'test';
export type VoucherSortOption = 'expiry_asc' | 'amount_desc' | 'amount_asc' | 'creator_asc';

interface UseVoucherFiltersProps {
    vouchers: VoucherSummary[];
    ownUserId?: string;
    initialStatusFilter?: string;
    initialStandardFilter?: string;
    initialFilter?: 'all' | 'received' | 'own' | 'expiringSoon';
    expiringSoonDays?: number;
}

export function getVoucherStatusKey(status: VoucherSummary['status'] | string | undefined): string {
    if (!status) return 'unknown';
    return (typeof status === 'string' ? status : (Object.keys(status)[0] || 'unknown')).toLowerCase();
}

export function matchesVoucherQuery(v: VoucherSummary, normalizedQuery: string): boolean {
    if (!normalizedQuery) return true;
    const fullName = `${v.creatorFirstName || ''} ${v.creatorLastName || ''}`.toLowerCase();
    const matchesName = fullName.includes(normalizedQuery);
    const matchesStandard = (v.displayStandardName || '').toLowerCase().includes(normalizedQuery) ||
                            (v.rawStandardName || '').toLowerCase().includes(normalizedQuery);
    const matchesCurrency = (v.displayCurrency || '').toLowerCase().includes(normalizedQuery) ||
                            (v.unit || '').toLowerCase().includes(normalizedQuery);
    const matchesId = (v.localInstanceId || '').toLowerCase().includes(normalizedQuery) ||
                      (v.creatorId || '').toLowerCase().includes(normalizedQuery);
    return matchesName || matchesStandard || matchesCurrency || matchesId;
}

export function useVoucherFilters({ 
    vouchers, 
    ownUserId,
    initialStatusFilter, 
    initialStandardFilter,
    initialFilter,
    expiringSoonDays = VOUCHER_EXPIRING_SOON_DAYS,
}: UseVoucherFiltersProps) {
    const [statusFilters, setStatusFilters] = useState<string[]>(initialStatusFilter ? [initialStatusFilter] : []);
    const [standardFilters, setStandardFilters] = useState<string[]>(initialStandardFilter ? [initialStandardFilter] : []);
    const [searchQuery, setSearchQuery] = useState<string>('');
    const [originFilter, setOriginFilter] = useState<VoucherOriginFilter>(
        initialFilter === 'received' ? 'received' : initialFilter === 'own' ? 'own' : 'all'
    );
    const [modeFilter, setModeFilter] = useState<VoucherModeFilter>('all');
    const [expiringSoonOnly, setExpiringSoonOnly] = useState<boolean>(initialFilter === 'expiringSoon');
    const [sortOption, setSortOption] = useState<VoucherSortOption>('expiry_asc');

    const statusCounts = useMemo(() => (vouchers || []).reduce((acc, v) => {
        if (!v) return acc;
        const s = getVoucherStatusKey(v.status);
        acc[s] = (acc[s] || 0) + 1;
        return acc;
    }, {} as Record<string, number>), [vouchers]);

    const standardCounts = useMemo(() => (vouchers || []).reduce((acc, v) => {
        if (!v || !v.displayStandardName) return acc;
        acc[v.displayStandardName] = (acc[v.displayStandardName] || 0) + 1;
        return acc;
    }, {} as Record<string, number>), [vouchers]);

    const [referenceTime] = useState(() => Date.now());

    const filteredVouchers = useMemo(() => {
        const query = searchQuery.trim().toLowerCase();

        const filtered = (vouchers || []).filter(v => {
            if (!v) return false;

            // 1. Status Filter
            const statusName = getVoucherStatusKey(v.status);
            if (statusFilters.length > 0 && !statusFilters.includes(statusName)) {
                return false;
            }

            // 2. Standard Filter
            if (standardFilters.length > 0 && !standardFilters.includes(v.displayStandardName || "")) {
                return false;
            }

            // 3. Origin Filter (Received vs Own)
            if (originFilter === 'own') {
                if (!ownUserId || !isSameIdentity(v.creatorId, ownUserId)) return false;
            } else if (originFilter === 'received') {
                if (ownUserId && isSameIdentity(v.creatorId, ownUserId)) return false;
            }

            // 4. Mode Filter (Real vs Test)
            if (modeFilter === 'real' && v.isTestVoucher) return false;
            if (modeFilter === 'test' && !v.isTestVoucher) return false;

            // 5. Expiring soon filter (< expiringSoonDays)
            if (expiringSoonOnly) {
                if (statusName !== 'active') return false;
                if (!isVoucherExpiringSoon(v.validUntil, referenceTime, expiringSoonDays)) return false;
            }

            // 6. Search Query
            if (query && !matchesVoucherQuery(v, query)) {
                return false;
            }

            return true;
        });

        // Sort vouchers
        return [...filtered].sort((a, b) => {
            switch (sortOption) {
                case 'expiry_asc': {
                    const timeA = a.validUntil ? new Date(a.validUntil).getTime() : Number.MAX_SAFE_INTEGER;
                    const timeB = b.validUntil ? new Date(b.validUntil).getTime() : Number.MAX_SAFE_INTEGER;
                    return timeA - timeB;
                }
                case 'amount_desc': {
                    const amtA = parseFloat(a.currentAmount || "0");
                    const amtB = parseFloat(b.currentAmount || "0");
                    return amtB - amtA;
                }
                case 'amount_asc': {
                    const amtA = parseFloat(a.currentAmount || "0");
                    const amtB = parseFloat(b.currentAmount || "0");
                    return amtA - amtB;
                }
                case 'creator_asc': {
                    const nameA = `${a.creatorFirstName || ''} ${a.creatorLastName || ''}`.trim() || a.creatorId || '';
                    const nameB = `${b.creatorFirstName || ''} ${b.creatorLastName || ''}`.trim() || b.creatorId || '';
                    return nameA.localeCompare(nameB);
                }
                default:
                    return 0;
            }
        });
    }, [vouchers, statusFilters, standardFilters, originFilter, modeFilter, expiringSoonOnly, expiringSoonDays, searchQuery, sortOption, ownUserId, referenceTime]);

    const activeFilterCount = statusFilters.length + 
        standardFilters.length + 
        (searchQuery ? 1 : 0) + 
        (originFilter !== 'all' ? 1 : 0) + 
        (modeFilter !== 'all' ? 1 : 0) + 
        (expiringSoonOnly ? 1 : 0);

    const toggleStatusFilter = (status: string) => {
        setStatusFilters(prev => prev.includes(status) ? prev.filter(s => s !== status) : [...prev, status]);
    };

    const toggleStandardFilter = (standard: string) => {
        setStandardFilters(prev => prev.includes(standard) ? prev.filter(s => s !== standard) : [...prev, standard]);
    };

    const resetFilters = () => {
        setStatusFilters([]);
        setStandardFilters([]);
        setSearchQuery('');
        setOriginFilter('all');
        setModeFilter('all');
        setExpiringSoonOnly(false);
        setSortOption('expiry_asc');
    };

    return {
        statusFilters,
        standardFilters,
        searchQuery,
        setSearchQuery,
        originFilter,
        setOriginFilter,
        modeFilter,
        setModeFilter,
        expiringSoonOnly,
        setExpiringSoonOnly,
        sortOption,
        setSortOption,
        statusCounts,
        standardCounts,
        filteredVouchers,
        activeFilterCount,
        toggleStatusFilter,
        toggleStandardFilter,
        resetFilters
    };
}
