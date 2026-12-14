import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { HostSyncAdminPanel } from '../HostSyncAdminPanel';
import {
  FrontendMemberPolicyDto,
  FrontendSyncAdminStatus,
  FrontendSyncRelocationResult,
} from '../../../../types';

vi.mock('../../../../services/updateService', () => ({
  updateService: {
    getUpdateSettings: vi.fn().mockResolvedValue({
      syncLatestVersion: null,
      syncReleaseUrl: null,
    }),
  },
}));

vi.mock('../../../../services/marketService', () => ({
  marketService: {
    exportSyncUpdateZip: vi.fn(),
  },
}));

vi.mock('../../../../utils/clipboard', () => ({
  copyToClipboard: vi.fn().mockResolvedValue(true),
}));

vi.mock('../../../../utils/fileIo', () => ({
  saveBytesToFile: vi.fn().mockResolvedValue(null),
}));

vi.mock('@tauri-apps/plugin-opener', () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
}));

const basePolicy: FrontendMemberPolicyDto = {
  directMin: 1,
  hop2Enabled: false,
  bridgeMin: 2,
  hop2Min: 2,
};

function makeAdminStatus(
  overrides: Partial<FrontendSyncAdminStatus> = {},
): FrontendSyncAdminStatus {
  return {
    descriptor: {
      writeUrl: 'https://old.example/sync.php',
      readUrl: 'https://old.example/d',
      dropPub: 'aa'.repeat(32),
      status: 'active',
    },
    adminPubkey: 'aa'.repeat(32),
    dataDir: 'data_dir',
    maxMembers: 50,
    maxTotalStorageMb: 100,
    maxUserStorageMb: 5,
    usedBytes: 1024,
    softWarning: false,
    cardPolicy: basePolicy,
    allow: [],
    totalMemberCount: 1,
    revocation: null,
    relocation: null,
    serverVersion: '0.4.0',
    serverRuntime: 'php',
    ...overrides,
  };
}

describe('HostSyncAdminPanel Stage 4B 2-step relocation', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('publishes immediate freeze revocation without a 14/30d grace dropdown', async () => {
    const onRevokeServer = vi.fn().mockResolvedValue(true);

    render(
      <HostSyncAdminPanel
        adminStatus={makeAdminStatus()}
        hostPolicy={basePolicy}
        onHostPolicyChange={vi.fn()}
        hostQuotas={{ maxTotalStorageMb: 100, maxMembers: 50, maxUserStorageMb: 5 }}
        onHostQuotasChange={vi.fn()}
        isUpdatingPolicy={false}
        isCopyingRustConfig={false}
        isRevokingServer={false}
        isDeletingAdmin={false}
        onUpdateHostPolicy={vi.fn()}
        onCopyRustConfig={vi.fn()}
        onRevokeServer={onRevokeServer}
        onCompleteRelocation={vi.fn()}
        onDeleteHost={vi.fn()}
        syncLatestVersion="0.4.0"
      />,
    );

    await userEvent.click(
      screen.getByRole('button', {
        name: /Sync-Dienst abkündigen \/ umziehen|Deprecate \/ migrate sync service/i,
      }),
    );

    expect(screen.queryByTestId('sync-host-revoke-grace-select')).not.toBeInTheDocument();
    expect(screen.queryByText(/14 days|30 days|14 Tage|30 Tage/i)).not.toBeInTheDocument();

    const inputs = screen.getAllByRole('textbox');
    await userEvent.type(inputs[0], 'https://new.example/sync');

    await userEvent.click(
      screen.getByRole('button', {
        name: /Abkündigung veröffentlichen|Publish notice/i,
      }),
    );

    await waitFor(() => {
      expect(onRevokeServer).toHaveBeenCalledWith({
        clearRevocation: false,
        reason: '',
        replacementUrl: 'https://new.example/sync',
      });
    });
  });

  it('supports rollback and completes Step 2 relocation with operator checklist banner', async () => {
    const onRevokeServer = vi.fn().mockResolvedValue(true);
    const completionResult: FrontendSyncRelocationResult = {
      status: makeAdminStatus({
        descriptor: {
          writeUrl: 'https://new.example/sync',
          readUrl: 'https://new.example/d',
          dropPub: 'aa'.repeat(32),
          status: 'active',
        },
        revocation: null,
        relocation: null,
      }),
      oldWriteUrl: 'https://old.example/sync.php',
      oldSignpostUpdated: true,
      lockPubVerified: true,
    };
    const onCompleteRelocation = vi.fn().mockResolvedValue(completionResult);

    const frozenStatus = makeAdminStatus({
      revocation: {
        dropPub: 'aa'.repeat(32),
        writeUrl: 'https://old.example/sync.php',
        issuedAt: 1_760_000_000,
        effectiveAt: 1_760_000_000,
        reason: 'Moving host',
        replacement: {
          writeUrl: 'https://new.example/sync',
          readUrl: 'https://new.example/d',
          dropPub: 'aa'.repeat(32),
        },
        signature: 'ff'.repeat(64),
      },
      relocation: {
        oldWriteUrl: 'https://old.example/sync.php',
        oldReadUrl: 'https://old.example/d',
        expectedLockPub: 'bb'.repeat(32),
        plannedWriteUrl: 'https://new.example/sync',
      },
    });

    render(
      <HostSyncAdminPanel
        adminStatus={frozenStatus}
        hostPolicy={basePolicy}
        onHostPolicyChange={vi.fn()}
        hostQuotas={{ maxTotalStorageMb: 100, maxMembers: 50, maxUserStorageMb: 5 }}
        onHostQuotasChange={vi.fn()}
        isUpdatingPolicy={false}
        isCopyingRustConfig={false}
        isRevokingServer={false}
        isDeletingAdmin={false}
        onUpdateHostPolicy={vi.fn()}
        onCopyRustConfig={vi.fn()}
        onRevokeServer={onRevokeServer}
        onCompleteRelocation={onCompleteRelocation}
        onDeleteHost={vi.fn()}
        syncLatestVersion="0.4.0"
      />,
    );

    expect(screen.getByTestId('sync-host-relocation-banner')).toBeInTheDocument();
    const targetInput = screen.getByTestId('sync-host-relocate-target-input') as HTMLInputElement;
    expect(targetInput.value).toBe('https://new.example/sync');

    await userEvent.click(screen.getByTestId('sync-host-revoke-rollback-button'));
    await waitFor(() => {
      expect(onRevokeServer).toHaveBeenCalledWith({
        clearRevocation: true,
        reason: '',
        replacementUrl: '',
      });
    });

    await userEvent.clear(targetInput);
    await userEvent.type(targetInput, 'https://final-new.example/sync');
    await userEvent.click(screen.getByTestId('sync-host-relocate-complete-button'));

    await waitFor(() => {
      expect(onCompleteRelocation).toHaveBeenCalledWith('https://final-new.example/sync');
    });
    expect(await screen.findByTestId('sync-host-relocation-completed')).toHaveTextContent(
      /lock\.enabled = false/,
    );
  });
});
