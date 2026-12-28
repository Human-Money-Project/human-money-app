import { describe, it, expect, beforeEach, vi } from 'vitest';
import { useState } from 'react';
import { render, screen, fireEvent } from '@testing-library/react';
import { UiModeProvider, useUiMode } from '../../../context/UiModeContext';
import { Advanced } from '../Advanced';
import { AdvancedDisclosure } from '../AdvancedDisclosure';
import { TechId } from '../TechId';
import { PresetOrCustom } from '../PresetOrCustom';
import { UiModeToggle } from '../UiModeToggle';
import { PageHeader } from '../PageHeader';
import { SegmentedTabs } from '../SegmentedTabs';

vi.mock('../../../utils/clipboard', () => ({
    copyToClipboard: vi.fn().mockResolvedValue(true),
}));

import { copyToClipboard } from '../../../utils/clipboard';

function ModeReader() {
    const { mode, isExpert } = useUiMode();
    return <span data-testid="mode-reader">{`${mode}:${isExpert}`}</span>;
}

describe('UI Mode Primitives', () => {
    beforeEach(() => {
        localStorage.clear();
        vi.clearAllMocks();
    });

    it('defaults UiModeProvider to simple mode and persists toggles across UiModeToggle variants', () => {
        render(
            <UiModeProvider>
                <ModeReader />
                <UiModeToggle variant="compact" />
                <UiModeToggle variant="full" />
                <UiModeToggle variant="bar" />
            </UiModeProvider>
        );

        expect(screen.getByTestId('mode-reader')).toHaveTextContent('simple:false');
        const simpleBtn = screen.getByTestId('ui-mode-simple');
        const expertBtn = screen.getByTestId('ui-mode-expert');
        expect(simpleBtn).toHaveAttribute('aria-pressed', 'true');
        expect(expertBtn).toHaveAttribute('aria-pressed', 'false');
        expect(simpleBtn).toHaveAttribute('aria-label');
        expect(simpleBtn.getAttribute('title')).toMatch(/.+:.+/);
        expect(expertBtn).toHaveAttribute('aria-label');
        expect(expertBtn.getAttribute('title')).toMatch(/.+:.+/);

        fireEvent.click(screen.getByTestId('ui-mode-card-expert'));

        expect(screen.getByTestId('mode-reader')).toHaveTextContent('expert:true');
        expect(screen.getByTestId('ui-mode-expert')).toHaveAttribute('aria-pressed', 'true');
        expect(localStorage.length).toBe(0);

        fireEvent.click(screen.getByTestId('ui-mode-simple'));
        expect(screen.getByTestId('mode-reader')).toHaveTextContent('simple:false');
        expect(screen.getByTestId('ui-mode-bar-simple')).toHaveAttribute('aria-pressed', 'true');
        expect(screen.getByTestId('ui-mode-bar-expert')).toHaveAttribute('aria-pressed', 'false');
        expect(screen.queryByTestId('ui-mode-bar-desc')).not.toBeInTheDocument();
        expect(screen.getByTestId('ui-mode-bar-simple').getAttribute('title')).toMatch(/.+:.+/);
        expect(screen.getByTestId('ui-mode-bar-expert').getAttribute('title')).toMatch(/.+:.+/);

        fireEvent.click(screen.getByTestId('ui-mode-bar-expert'));
        expect(screen.getByTestId('mode-reader')).toHaveTextContent('expert:true');
        expect(screen.getByTestId('ui-mode-bar-expert')).toHaveAttribute('aria-pressed', 'true');
        expect(screen.getByTestId('ui-mode-bar-simple')).toHaveAttribute('aria-pressed', 'false');
        expect(screen.queryByTestId('ui-mode-bar-desc')).not.toBeInTheDocument();
        expect(localStorage.length).toBe(0);
    });

    it('renders <Advanced> children only in expert mode', () => {
        render(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <Advanced>
                    <div data-testid="expert-only-block">Technical JSON</div>
                </Advanced>
            </UiModeProvider>
        );

        expect(screen.queryByTestId('expert-only-block')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('expert-only-block')).toBeInTheDocument();
    });

    it('keeps AdvancedDisclosure collapsed in simple mode (with customized badge), opens in expert mode, and auto-opens + focuses on error', () => {
        const { rerender } = render(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <AdvancedDisclosure
                    title="Network Server"
                    isCustom={true}
                    hasError={false}
                    toggleTestId="adv-disc-toggle"
                    contentTestId="adv-disc-content"
                >
                    <input data-testid="adv-disc-input" defaultValue="" />
                </AdvancedDisclosure>
            </UiModeProvider>
        );

        // Simple mode: collapsed, shows customized badge
        expect(screen.queryByTestId('adv-disc-content')).not.toBeInTheDocument();
        expect(screen.getByTestId('advanced-disclosure-custom-badge')).toBeInTheDocument();

        // Expert mode: automatically opens
        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('adv-disc-content')).toBeInTheDocument();
        expect(screen.queryByTestId('advanced-disclosure-custom-badge')).not.toBeInTheDocument();

        // Back to simple mode: collapsed again
        fireEvent.click(screen.getByTestId('ui-mode-simple'));
        expect(screen.queryByTestId('adv-disc-content')).not.toBeInTheDocument();

        // Trigger validation error: opens and focuses input
        rerender(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <AdvancedDisclosure
                    title="Network Server"
                    isCustom={true}
                    hasError={true}
                    toggleTestId="adv-disc-toggle"
                    contentTestId="adv-disc-content"
                >
                    <input data-testid="adv-disc-input" defaultValue="" />
                </AdvancedDisclosure>
            </UiModeProvider>
        );

        expect(screen.getByTestId('adv-disc-content')).toBeInTheDocument();
        expect(screen.getByTestId('adv-disc-input')).toHaveFocus();
    });

    it('renders TechId without raw did:key in DOM in simple mode, shortens dynamically in expert mode by default, and copies full value', () => {
        const sampleDid = 'did:key:z6MkuSampleUserIdentifierALICE1';

        const { container } = render(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <TechId value={sampleDid} kind="did" />
            </UiModeProvider>
        );

        // Simple mode: shows minimal `did:…xxxx` fingerprint, never leaks raw did:key string into DOM attributes or text
        expect(screen.getByTestId('tech-id-value')).toHaveTextContent('did:…ICE1');
        expect(container.innerHTML).not.toContain('did:key:');

        fireEvent.click(screen.getByTestId('tech-id-copy'));
        expect(copyToClipboard).toHaveBeenCalledWith(sampleDid);

        // Expert mode: defaults to single-line dynamic shortened DID with full tooltip
        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        const valueEl = screen.getByTestId('tech-id-value');
        expect(valueEl).toHaveTextContent('did:key:z6MkuSam…ICE1');
        expect(valueEl).toHaveAttribute('title', sampleDid);
        expect(valueEl).toHaveClass('whitespace-nowrap');

        fireEvent.click(valueEl);
        expect(copyToClipboard).toHaveBeenLastCalledWith(sampleDid);
    });

    it('renders full DID only when full prop is set in expert mode and keeps non-DID full in expert mode', () => {
        const longDid = 'did:key:z6MkuSampleUserIdentifierALICE1';

        render(
            <UiModeProvider initialMode="expert">
                <TechId value={longDid} kind="did" full />
                <TechId value="bundle-1234567890" kind="bundle" />
            </UiModeProvider>
        );

        const values = screen.getAllByTestId('tech-id-value');
        expect(values[0]).toHaveTextContent(longDid);
        expect(values[1]).toHaveTextContent('bundle-1234567890');
    });

    it('supports hiding avatar and copy button for tight DID slots', () => {
        const longDid = 'did:key:z6MkuSampleUserIdentifierALICE1';

        const { container } = render(
            <UiModeProvider initialMode="simple">
                <TechId value={longDid} kind="did" compact copyable={false} showAvatar={false} />
            </UiModeProvider>
        );

        expect(screen.getByTestId('tech-id-value')).toHaveTextContent('did:…ICE1');
        expect(screen.queryByTestId('tech-id-copy')).not.toBeInTheDocument();
        expect(container.querySelector('svg')).not.toBeInTheDocument();
    });

    it('shows presets + custom badge in simple mode and custom controls in expert mode in PresetOrCustom', () => {
        const handlePresetChange = vi.fn();
        const presets = [
            { id: 'near' as const, title: 'Nah', description: 'Direct only' },
            { id: 'medium' as const, title: 'Mittel', description: 'Standard', recommended: true },
            { id: 'far' as const, title: 'Weit', description: 'Extended' },
        ];
        const { rerender } = render(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <PresetOrCustom<'near' | 'medium' | 'far'>
                    presets={presets}
                    value="custom"
                    onChange={handlePresetChange}
                    renderCustom={() => <div data-testid="custom-sliders">Raw Hops Slider</div>}
                />
            </UiModeProvider>
        );

        expect(screen.getByTestId('preset-custom-status')).toBeInTheDocument();
        expect(screen.queryByTestId('custom-sliders')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('preset-option-near'));
        expect(handlePresetChange).toHaveBeenCalledWith('near');

        rerender(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <PresetOrCustom<'near' | 'medium' | 'far'>
                    presets={presets}
                    value="near"
                    onChange={handlePresetChange}
                    renderCustom={() => <div data-testid="custom-sliders">Raw Hops Slider</div>}
                />
            </UiModeProvider>
        );

        expect(screen.queryByTestId('preset-custom-status')).not.toBeInTheDocument();
        expect(screen.getByTestId('preset-option-near')).toHaveAttribute('aria-pressed', 'true');
        expect(screen.getByTestId('preset-option-medium')).toHaveAttribute('aria-pressed', 'false');

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('custom-sliders')).toBeInTheDocument();
    });

    it('keeps PageHeader.menuActions inside the more menu in both simple and expert mode without inline overflow', () => {
        const { rerender } = render(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <PageHeader
                    title="My Page"
                    actions={<button type="button">Primary</button>}
                    menuActions={
                        <>
                            <button type="button" data-testid="menu-header-action">JSON Export</button>
                            <button type="button" data-testid="disabled-header-action" disabled>Cooldown</button>
                        </>
                    }
                    menuBusy={false}
                    menuActive={false}
                />
            </UiModeProvider>
        );

        // Simple mode: action is inside menu, hidden until opened
        expect(screen.queryByTestId('menu-header-action')).not.toBeInTheDocument();
        const trigger = screen.getByTestId('page-header-more-actions');
        expect(trigger).toHaveAttribute('aria-controls');
        expect(trigger).not.toHaveAttribute('aria-busy');
        expect(trigger).not.toHaveAttribute('data-active');

        fireEvent.click(trigger);
        const menu = screen.getByTestId('page-header-more-menu');
        expect(menu).toBeInTheDocument();
        expect(menu.id).toBe(trigger.getAttribute('aria-controls'));
        expect(screen.getByTestId('menu-header-action')).toBeInTheDocument();

        // Clicking menu whitespace or a disabled button must NOT close the menu
        fireEvent.click(menu);
        expect(screen.getByTestId('page-header-more-menu')).toBeInTheDocument();
        fireEvent.click(screen.getByTestId('disabled-header-action'));
        expect(screen.getByTestId('page-header-more-menu')).toBeInTheDocument();

        // Outside pointerdown closes the menu cleanly
        fireEvent.pointerDown(document.body);
        expect(screen.queryByTestId('page-header-more-menu')).not.toBeInTheDocument();

        // Escape closes menu and restores focus to the trigger button
        fireEvent.click(trigger);
        expect(screen.getByTestId('page-header-more-menu')).toBeInTheDocument();
        fireEvent.keyDown(document, { key: 'Escape' });
        expect(screen.queryByTestId('page-header-more-menu')).not.toBeInTheDocument();
        expect(document.activeElement).toBe(trigger);

        // Expert mode: menu stays compact inside the more-actions trigger (no inline button flood)
        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('page-header-more-actions')).toBeInTheDocument();
        expect(screen.queryByTestId('menu-header-action')).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('page-header-more-actions'));
        expect(screen.getByTestId('menu-header-action')).toBeInTheDocument();

        // Clicking an enabled action closes the menu
        fireEvent.click(screen.getByTestId('menu-header-action'));
        expect(screen.queryByTestId('page-header-more-menu')).not.toBeInTheDocument();

        // menuBusy and menuActive surface on the closed trigger button
        rerender(
            <UiModeProvider>
                <UiModeToggle variant="compact" />
                <PageHeader
                    title="My Page"
                    actions={<button type="button">Primary</button>}
                    menuActions={<button type="button" data-testid="menu-header-action">JSON Export</button>}
                    menuBusy={true}
                    menuActive={true}
                />
            </UiModeProvider>
        );
        const updatedTrigger = screen.getByTestId('page-header-more-actions');
        expect(updatedTrigger).toHaveAttribute('aria-busy', 'true');
        expect(updatedTrigger).toHaveAttribute('data-active', 'true');
        expect(updatedTrigger.className).toContain('border-theme-primary/50');
    });

    it('SegmentedTabs hides advancedOnly tabs in simple mode and normalizes activeTab to first visible tab', () => {
        function TabHarness() {
            const [active, setActive] = useState<'general' | 'advanced'>('general');
            return (
                <>
                    <UiModeToggle variant="compact" />
                    <span data-testid="active-tab-value">{active}</span>
                    <SegmentedTabs
                        activeTab={active}
                        onChange={setActive}
                        tabs={[
                            { id: 'general', label: 'General' },
                            { id: 'advanced', label: 'Advanced', advancedOnly: true },
                        ]}
                    />
                </>
            );
        }

        render(
            <UiModeProvider initialMode="simple">
                <TabHarness />
            </UiModeProvider>
        );

        expect(screen.getAllByRole('tab')).toHaveLength(1);
        expect(screen.queryByRole('tab', { name: 'Advanced' })).not.toBeInTheDocument();

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getAllByRole('tab')).toHaveLength(2);
        fireEvent.click(screen.getByRole('tab', { name: 'Advanced' }));
        expect(screen.getByTestId('active-tab-value')).toHaveTextContent('advanced');

        fireEvent.click(screen.getByTestId('ui-mode-simple'));
        expect(screen.getAllByRole('tab')).toHaveLength(1);
        expect(screen.getByTestId('active-tab-value')).toHaveTextContent('general');
        expect(screen.getByRole('tab', { name: 'General' })).toHaveAttribute('aria-selected', 'true');

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('active-tab-value')).toHaveTextContent('general');
    });

    it('SegmentedTabs skips disabled first visible tab when normalizing hidden advancedOnly activeTab', () => {
        function DisabledFirstTabHarness() {
            const [active, setActive] = useState<'disabledFirst' | 'enabledSecond' | 'advanced'>('advanced');
            return (
                <>
                    <UiModeToggle variant="compact" />
                    <span data-testid="active-tab-disabled-test">{active}</span>
                    <SegmentedTabs
                        activeTab={active}
                        onChange={setActive}
                        tabs={[
                            { id: 'disabledFirst', label: 'Disabled First', disabled: true },
                            { id: 'enabledSecond', label: 'Enabled Second' },
                            { id: 'advanced', label: 'Advanced', advancedOnly: true },
                        ]}
                    />
                </>
            );
        }

        render(
            <UiModeProvider initialMode="simple">
                <DisabledFirstTabHarness />
            </UiModeProvider>
        );

        expect(screen.getByTestId('active-tab-disabled-test')).toHaveTextContent('enabledSecond');
        expect(screen.getByRole('tab', { name: 'Enabled Second' })).toHaveAttribute('aria-selected', 'true');
    });

    it('SegmentedTabs hideWhenSingle hides tablist in simple mode while still normalizing activeTab when leaving expert mode', () => {
        function HideSingleHarness() {
            const [active, setActive] = useState<'payments' | 'events'>('payments');
            return (
                <>
                    <UiModeToggle variant="compact" />
                    <span data-testid="hide-single-active">{active}</span>
                    <SegmentedTabs
                        hideWhenSingle
                        activeTab={active}
                        onChange={setActive}
                        tabs={[
                            { id: 'payments', label: 'Payments' },
                            { id: 'events', label: 'Event log', advancedOnly: true },
                        ]}
                    />
                </>
            );
        }

        render(
            <UiModeProvider initialMode="simple">
                <HideSingleHarness />
            </UiModeProvider>
        );

        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        expect(screen.getByTestId('hide-single-active')).toHaveTextContent('payments');

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByRole('tablist')).toBeInTheDocument();
        fireEvent.click(screen.getByRole('tab', { name: 'Event log' }));
        expect(screen.getByTestId('hide-single-active')).toHaveTextContent('events');

        fireEvent.click(screen.getByTestId('ui-mode-simple'));
        expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
        expect(screen.getByTestId('hide-single-active')).toHaveTextContent('payments');

        fireEvent.click(screen.getByTestId('ui-mode-expert'));
        expect(screen.getByTestId('hide-single-active')).toHaveTextContent('payments');
    });
});
