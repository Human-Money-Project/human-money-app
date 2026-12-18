import { invoke } from '@tauri-apps/api/core';

export interface HmnnIssuerOptionDto {
    serverId: number;
    issuerUrl: string;
    topupUrl?: string | null;
    registerUrl?: string | null;
    isPrimary: boolean;
    roamingRemainingUnits: number;
}

export interface HmnnCellSummaryDto {
    networkIdHex: string;
    cellName: string;
    cellTier: number;
    primaryServerId: number;
    totalAvailableUnits: number;
    initialGrantedUnits: number;
    escrowedUnits: number;
    overdraftDebtUnits: number;
    lowBalanceWarning: boolean;
    activeRoamingPassCount: number;
    notaryCount: number;
    certValidUntilMonth: number;
    primaryTopupUrl?: string | null;
    primaryRegisterUrl?: string | null;
    issuers: HmnnIssuerOptionDto[];
    lastQuotaRefreshUtc: number;
}

export const hmnnService = {
    async listHmnnCells(): Promise<HmnnCellSummaryDto[]> {
        return await invoke<HmnnCellSummaryDto[]>('list_hmnn_cells');
    },

    async joinHmnnCell(uri: string, password?: string | null): Promise<HmnnCellSummaryDto> {
        return await invoke<HmnnCellSummaryDto>('join_hmnn_cell', {
            uri,
            password: password ?? null,
        });
    },

    async refreshHmnnCell(
        networkIdHex: string,
        password?: string | null,
    ): Promise<HmnnCellSummaryDto> {
        return await invoke<HmnnCellSummaryDto>('refresh_hmnn_cell', {
            networkIdHex,
            password: password ?? null,
        });
    },

    async switchHmnnPrimaryIssuer(
        networkIdHex: string,
        newServerId: number,
        password?: string | null,
    ): Promise<HmnnCellSummaryDto> {
        return await invoke<HmnnCellSummaryDto>('switch_hmnn_primary_issuer', {
            networkIdHex,
            newServerId,
            password: password ?? null,
        });
    },

    async removeHmnnCell(networkIdHex: string, password?: string | null): Promise<void> {
        await invoke<void>('remove_hmnn_cell', {
            networkIdHex,
            password: password ?? null,
        });
    },
};
