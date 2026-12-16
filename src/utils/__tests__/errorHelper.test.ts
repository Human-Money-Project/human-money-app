import { describe, expect, it } from 'vitest';
import type { TFunction } from 'i18next';
import { translateErrorList } from '../errorHelper';

describe('translateErrorList', () => {
  const mockT = ((key: string) => {
    const map: Record<string, string> = {
      'error.sync.unreachable': 'Sync service is unreachable.',
      'error.sync.noRecipientAddress': 'No recipient address.',
    };
    return map[key] ?? key;
  }) as unknown as TFunction;

  it('translates error codes and removes duplicate entries while preserving order', () => {
    const result = translateErrorList(
      ['error.sync.unreachable', 'error.sync.noRecipientAddress', 'error.sync.unreachable'],
      mockT,
      ' | ',
    );
    expect(result).toBe('Sync service is unreachable. | No recipient address.');
  });
});
