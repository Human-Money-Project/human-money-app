// src/components/auth/CreateNewProfile.tsx
import { useState, useEffect, useRef, FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { AlertTriangle, ArrowLeft, CheckCircle2, Fingerprint, Lock, RefreshCw } from 'lucide-react';
import logo from '../../assets/logo.png';
import { profileService } from '../../services/profileService';
import { authService } from '../../services/authService';
import { recoveryService } from '../../services/recoveryService';
import { ActiveRecoverySessionDto, MnemonicLanguage } from '../../types';
import { isBackendError, translateError } from '../../utils/errorHelper';
import { logger } from '../../utils/log';
import { cleanSeedText, pickControlWordIndices } from '../../utils/seedUtils';
import { isAndroidPlatform } from '../../utils/platform';
import { Button } from '../ui/Button';
import { Input } from '../ui/Input';
import { AuthLayout } from './AuthLayout';
import {
    ExpertDeviceSettingsCard,
    ProfileCredentialsCard,
    StandardQuickCreateStep,
} from './CreateProfileCredentialSteps';
import {
    ConfirmSeedStep,
    ConfirmationWord,
    DisplaySeedStep,
} from './CreateProfileSeedSteps';
import { ResumeSocialRecoveryBanner } from './ResumeSocialRecoveryBanner';
import { detectSystemMnemonicLanguage } from './SeedPhraseInput';

type WizardStep = 'display_seed' | 'confirm_seed' | 'set_password' | 'post_create_quick_access';

interface CreateNewProfileProps {
    onProfileCreated: (profileName?: string, folderName?: string) => void;
    onSwitchToLogin?: () => void;
    onSwitchToRestore?: (method?: 'social' | 'words_or_sheet' | 'file_or_folder') => void;
    defaultExpertMode?: boolean;
}

export function CreateNewProfile({
    onProfileCreated,
    onSwitchToLogin,
    onSwitchToRestore,
    defaultExpertMode,
}: CreateNewProfileProps) {
    const { t, i18n } = useTranslation();
    const [isExpertMode, setIsExpertMode] = useState<boolean>(defaultExpertMode ?? false);
    const [retainMnemonic, setRetainMnemonic] = useState<boolean>(true);
    const [activeSocialSession, setActiveSocialSession] =
        useState<ActiveRecoverySessionDto | null>(null);

    const [wizardStep, setWizardStep] = useState<WizardStep>('display_seed');
    const [generatedSeed, setGeneratedSeed] = useState<string[]>([]);
    const [wordCount, setWordCount] = useState<12 | 24>(12);
    const passphraseOrdinal = i18n.language?.startsWith('de')
        ? wordCount === 12
            ? '13.'
            : '25.'
        : wordCount === 12
          ? '13th'
          : '25th';
    const [selectedLanguage, setSelectedLanguage] = useState<MnemonicLanguage>(() =>
        detectSystemMnemonicLanguage(i18n.language)
    );
    const [feedbackMsg, setFeedbackMsg] = useState('');
    const [feedbackType, setFeedbackType] = useState<'error' | 'success'>('error');
    const [isLoading, setIsLoading] = useState(false);

    const [confirmationWords, setConfirmationWords] = useState<ConfirmationWord[]>([]);
    const [userConfirmationInput, setUserConfirmationInput] = useState<Record<number, string>>({});
    const [isBulkMode, setIsBulkMode] = useState(false);
    const [bulkSeedInput, setBulkSeedInput] = useState('');

    const [passphrase, setPassphrase] = useState<string>('');
    const [confirmPassphrase, setConfirmPassphrase] = useState<string>('');
    const [showPassphraseAccordion, setShowPassphraseAccordion] = useState(false);
    const [profileName, setProfileName] = useState('');
    const [password, setPassword] = useState('');
    const [confirmPassword, setConfirmPassword] = useState('');
    const [createdProfileInfo, setCreatedProfileInfo] = useState<{
        profileName: string;
        folderName?: string;
        biometricAvailable: boolean;
    } | null>(null);
    const [quickPinMode, setQuickPinMode] = useState(false);
    const [quickPin, setQuickPin] = useState('');
    const [quickPinConfirm, setQuickPinConfirm] = useState('');
    const [quickAccessBusy, setQuickAccessBusy] = useState(false);
    const [quickAccessError, setQuickAccessError] = useState('');
    const passwordInputRef = useRef<HTMLInputElement>(null);
    const confirmTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const createTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null);

    useEffect(() => {
        return () => {
            if (confirmTimeoutRef.current) clearTimeout(confirmTimeoutRef.current);
            if (createTimeoutRef.current) clearTimeout(createTimeoutRef.current);
        };
    }, []);

    useEffect(() => {
        void logger.debug('CreateNewProfile component displayed');
        recoveryService
            .getActiveRecoverySession?.()
            ?.then((session) =>
                setActiveSocialSession(
                    session && session.sessionMode !== 'reset_local_password' ? session : null
                )
            )
            ?.catch(() => setActiveSocialSession(null));
    }, []);

    useEffect(() => {
        let active = true;
        async function generateNewSeed() {
            setIsLoading(true);
            try {
                const newSeed: string = await profileService.generateMnemonic(
                    wordCount,
                    selectedLanguage
                );
                if (!active) return;
                setGeneratedSeed(newSeed.split(' '));
            } catch (e) {
                if (!active) return;
                setFeedbackType('error');
                setFeedbackMsg(`${t('profile.errorPrefix')}: ${translateError(e, t)}`);
            } finally {
                if (active) setIsLoading(false);
            }
        }
        void generateNewSeed();
        return () => {
            active = false;
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [wordCount, selectedLanguage]);

    useEffect(() => {
        if (!isBulkMode) return;
        const cleaned = cleanSeedText(bulkSeedInput);
        if (
            (/[0-9.,\-:]/.test(bulkSeedInput) || /\s\s/.test(bulkSeedInput)) &&
            cleaned !== bulkSeedInput
        ) {
            setBulkSeedInput(cleaned);
        }
    }, [bulkSeedInput, isBulkMode]);

    const prepareConfirmationStep = () => {
        const selected = pickControlWordIndices(generatedSeed.length).map((index) => ({
            index,
            value: '',
        }));
        setConfirmationWords(selected);
        setUserConfirmationInput({});
        setBulkSeedInput('');
        setIsBulkMode(false);
        setFeedbackMsg('');
        setWizardStep('confirm_seed');
    };

    const handleConfirmSeedSubmit = (e: FormEvent) => {
        e.preventDefault();

        if (passphrase !== confirmPassphrase) {
            setFeedbackType('error');
            setFeedbackMsg(t('profile.passphraseMismatch'));
            return;
        }

        if (isBulkMode) {
            if (cleanSeedText(bulkSeedInput) !== generatedSeed.join(' ')) {
                setFeedbackType('error');
                setFeedbackMsg(t('profile.seedMismatch'));
                return;
            }
        } else {
            for (const word of confirmationWords) {
                if (userConfirmationInput[word.index] !== generatedSeed[word.index]) {
                    setFeedbackType('error');
                    setFeedbackMsg(t('profile.seedWordsIncorrect'));
                    return;
                }
            }
        }
        setFeedbackType('success');
        setFeedbackMsg(t('profile.seedConfirmed'));
        if (confirmTimeoutRef.current) clearTimeout(confirmTimeoutRef.current);
        confirmTimeoutRef.current = setTimeout(() => {
            setFeedbackMsg('');
            setWizardStep('set_password');
        }, 1000);
    };

    const handleFinalizeProfile = async (e?: FormEvent) => {
        e?.preventDefault();
        const trimmedName = profileName.trim();
        if (!trimmedName) {
            setFeedbackType('error');
            setFeedbackMsg(t('profile.profileNameRequired'));
            return;
        }
        if (password !== confirmPassword) {
            setFeedbackType('error');
            setFeedbackMsg(t('profile.passwordMismatch'));
            return;
        }
        if (password.length < 8) {
            setFeedbackType('error');
            setFeedbackMsg(t('profile.passwordMinLength'));
            return;
        }
        if (isExpertMode && passphrase !== confirmPassphrase) {
            setFeedbackType('error');
            setFeedbackMsg(t('profile.passphraseMismatch'));
            return;
        }

        setIsLoading(true);
        setFeedbackMsg(t('profile.creatingProgress'));
        if (createTimeoutRef.current) clearTimeout(createTimeoutRef.current);
        createTimeoutRef.current = setTimeout(async () => {
            try {
                let mnemonic = generatedSeed.join(' ');
                if (!isExpertMode && (!mnemonic.trim() || generatedSeed.length < 12)) {
                    mnemonic = await profileService.generateMnemonic(12, selectedLanguage);
                }
                const localInstanceId = await authService.getLocalInstanceId();
                await profileService.createProfile({
                    profileName: trimmedName,
                    mnemonic,
                    passphrase: isExpertMode ? passphrase || undefined : undefined,
                    password,
                    localInstanceId,
                    language: selectedLanguage,
                    retainMnemonic: isExpertMode ? retainMnemonic : true,
                    isSeedRecovery: false,
                    initialReachPreset: 'medium',
                });
                const listed = await authService.listProfiles().catch(() => []);
                const created = Array.isArray(listed)
                    ? listed.find((p) => p.profileName === trimmedName)
                    : undefined;
                setFeedbackMsg('');
                if (isAndroidPlatform() && created?.folderName) {
                    const pinDto = await authService
                        .getProfilePinStatus(created.folderName)
                        .catch(() => null);
                    setCreatedProfileInfo({
                        profileName: trimmedName,
                        folderName: created.folderName,
                        biometricAvailable: Boolean(pinDto?.biometricAvailable),
                    });
                    setQuickAccessError('');
                    setQuickPinMode(false);
                    setWizardStep('post_create_quick_access');
                } else {
                    setPassword('');
                    setConfirmPassword('');
                    onProfileCreated(trimmedName, created?.folderName);
                }
            } catch (err) {
                setFeedbackType('error');
                setFeedbackMsg(`${t('profile.errorPrefix')}: ${translateError(err, t)}`);
            } finally {
                setIsLoading(false);
            }
        }, 150);
    };

    const finishPostCreateQuickAccess = () => {
        const info = createdProfileInfo;
        setPassword('');
        setConfirmPassword('');
        setQuickPin('');
        setQuickPinConfirm('');
        setQuickAccessError('');
        setCreatedProfileInfo(null);
        onProfileCreated(info?.profileName, info?.folderName);
    };

    const handleEnablePostCreateBiometric = async () => {
        if (!createdProfileInfo?.folderName || quickAccessBusy) return;
        setQuickAccessBusy(true);
        setQuickAccessError('');
        try {
            await authService.enableProfileBiometric(password, createdProfileInfo.folderName, {
                promptTitle: t('auth.biometricPromptTitle'),
                promptSubtitle: t('auth.biometricPromptSubtitle'),
                promptNegative: t('common.cancel'),
            });
            finishPostCreateQuickAccess();
        } catch (err) {
            if (isBackendError(err) && err.code === 'error.auth.biometricCancelled') {
                setQuickAccessError('');
            } else {
                setQuickAccessError(translateError(err, t));
            }
        } finally {
            setQuickAccessBusy(false);
        }
    };

    const handleEnablePostCreatePin = async (e: FormEvent) => {
        e.preventDefault();
        if (!createdProfileInfo?.folderName || quickAccessBusy) return;
        if (!/^\d{6,8}$/.test(quickPin)) {
            setQuickAccessError(t('settings.pinValidationDigits'));
            return;
        }
        if (quickPin !== quickPinConfirm) {
            setQuickAccessError(t('settings.pinValidationMismatch'));
            return;
        }
        setQuickAccessBusy(true);
        setQuickAccessError('');
        try {
            await authService.enableProfilePin(
                password,
                quickPin,
                'dailyPay',
                createdProfileInfo.folderName
            );
            finishPostCreateQuickAccess();
        } catch (err) {
            setQuickAccessError(translateError(err, t));
        } finally {
            setQuickAccessBusy(false);
        }
    };

    const renderContent = () => {
        if (wizardStep === 'post_create_quick_access' && createdProfileInfo) {
            return (
                <div className="space-y-5 text-center" data-testid="post-create-quick-access">
                    <div className="mx-auto w-14 h-14 rounded-2xl bg-theme-primary/10 text-theme-primary flex items-center justify-center">
                        <Fingerprint size={28} />
                    </div>
                    <div className="space-y-1.5">
                        <h2 className="text-xl font-black text-theme-secondary">
                            {t('auth.postCreateQuickAccessTitle')}
                        </h2>
                        <p className="text-xs text-theme-light leading-relaxed">
                            {t('auth.postCreateQuickAccessDesc')}
                        </p>
                    </div>
                    {quickAccessError && (
                        <div
                            role="alert"
                            className="rounded-xl border border-rose-200 bg-rose-50 px-3 py-2 text-xs font-semibold text-rose-700"
                        >
                            {quickAccessError}
                        </div>
                    )}
                    {!quickPinMode ? (
                        <div className="space-y-3">
                            {createdProfileInfo.biometricAvailable && (
                                <Button
                                    type="button"
                                    disabled={quickAccessBusy}
                                    data-testid="post-create-biometric-btn"
                                    onClick={() => void handleEnablePostCreateBiometric()}
                                    className="w-full py-3.5 rounded-2xl gap-2"
                                >
                                    <Fingerprint size={18} />
                                    <span>{t('auth.postCreateEnableFingerprint')}</span>
                                </Button>
                            )}
                            <Button
                                type="button"
                                variant={createdProfileInfo.biometricAvailable ? 'secondary' : 'primary'}
                                disabled={quickAccessBusy}
                                data-testid="post-create-pin-open-btn"
                                onClick={() => {
                                    setQuickAccessError('');
                                    setQuickPinMode(true);
                                }}
                                className="w-full py-3.5 rounded-2xl gap-2"
                            >
                                <Lock size={16} />
                                <span>{t('auth.postCreateEnablePin')}</span>
                            </Button>
                            <button
                                type="button"
                                disabled={quickAccessBusy}
                                data-testid="post-create-skip-btn"
                                onClick={finishPostCreateQuickAccess}
                                className="text-xs font-semibold text-theme-light hover:text-theme-primary transition-colors cursor-pointer pt-1"
                            >
                                {t('auth.postCreateSkipLater')}
                            </button>
                        </div>
                    ) : (
                        <form onSubmit={(e) => void handleEnablePostCreatePin(e)} className="space-y-3 text-left">
                            <Input
                                type="password"
                                inputMode="numeric"
                                maxLength={8}
                                value={quickPin}
                                onChange={(e) => setQuickPin(e.target.value.replace(/\D/g, '').slice(0, 8))}
                                placeholder={t('settings.pinInputPlaceholder')}
                                data-testid="post-create-pin-input"
                            />
                            <Input
                                type="password"
                                inputMode="numeric"
                                maxLength={8}
                                value={quickPinConfirm}
                                onChange={(e) => setQuickPinConfirm(e.target.value.replace(/\D/g, '').slice(0, 8))}
                                placeholder={t('settings.pinConfirmPlaceholder')}
                                data-testid="post-create-pin-confirm-input"
                            />
                            <div className="flex justify-between gap-2 pt-1">
                                <Button
                                    type="button"
                                    variant="secondary"
                                    size="sm"
                                    disabled={quickAccessBusy}
                                    onClick={() => setQuickPinMode(false)}
                                >
                                    {t('common.back')}
                                </Button>
                                <Button
                                    type="submit"
                                    size="sm"
                                    disabled={quickAccessBusy || quickPin.length < 6 || quickPinConfirm.length < 6}
                                    data-testid="post-create-pin-save-btn"
                                >
                                    {t('settings.pinSaveButton')}
                                </Button>
                            </div>
                        </form>
                    )}
                </div>
            );
        }

        if (!isExpertMode) {
            return (
                <StandardQuickCreateStep
                    profileName={profileName}
                    password={password}
                    confirmPassword={confirmPassword}
                    isLoading={isLoading}
                    onProfileNameChange={setProfileName}
                    onPasswordChange={setPassword}
                    onConfirmPasswordChange={setConfirmPassword}
                    onSubmit={handleFinalizeProfile}
                    onEnterExpertMode={() => setIsExpertMode(true)}
                    onSwitchToLogin={onSwitchToLogin}
                />
            );
        }

        switch (wizardStep) {
            case 'display_seed':
                return (
                    <DisplaySeedStep
                        generatedSeed={generatedSeed}
                        selectedLanguage={selectedLanguage}
                        wordCount={wordCount}
                        passphrase={passphrase}
                        passphraseOrdinal={passphraseOrdinal}
                        showPassphraseAccordion={showPassphraseAccordion}
                        isLoading={isLoading}
                        onHideExpertMode={() => setIsExpertMode(false)}
                        onLanguageChange={setSelectedLanguage}
                        onWordCountChange={setWordCount}
                        onTogglePassphraseAccordion={() =>
                            setShowPassphraseAccordion((prev) => !prev)
                        }
                        onPassphraseChange={setPassphrase}
                        onProceed={prepareConfirmationStep}
                        onSwitchToLogin={onSwitchToLogin}
                    />
                );

            case 'confirm_seed':
                return (
                    <ConfirmSeedStep
                        isBulkMode={isBulkMode}
                        bulkSeedInput={bulkSeedInput}
                        confirmationWords={confirmationWords}
                        userConfirmationInput={userConfirmationInput}
                        passphrase={passphrase}
                        confirmPassphrase={confirmPassphrase}
                        onToggleBulkMode={() => {
                            setIsBulkMode((prev) => !prev);
                            setFeedbackMsg('');
                        }}
                        onBulkSeedChange={setBulkSeedInput}
                        onWordInputChange={(index, value) =>
                            setUserConfirmationInput((prev) => ({
                                ...prev,
                                [index]: value.trim().toLowerCase(),
                            }))
                        }
                        onConfirmPassphraseChange={setConfirmPassphrase}
                        onBack={() => {
                            if (confirmTimeoutRef.current) {
                                clearTimeout(confirmTimeoutRef.current);
                                confirmTimeoutRef.current = null;
                            }
                            setFeedbackMsg('');
                            setWizardStep('display_seed');
                        }}
                        onSubmit={handleConfirmSeedSubmit}
                    />
                );

            case 'set_password':
                return (
                    <form
                        onSubmit={handleFinalizeProfile}
                        className="space-y-6 sm:space-y-8 animate-in slide-in-from-right-8 duration-500 pb-10"
                    >
                        <div className="text-center space-y-2">
                            <h2 className="text-2xl font-black text-theme-primary tracking-tight">
                                {t('profile.step3Title')}
                            </h2>
                            <p className="text-sm font-medium text-theme-light">
                                {t('profile.step3Subtitle')}
                            </p>
                        </div>

                        <div className="space-y-6">
                            <ProfileCredentialsCard
                                profileName={profileName}
                                password={password}
                                confirmPassword={confirmPassword}
                                onProfileNameChange={setProfileName}
                                onPasswordChange={setPassword}
                                onConfirmPasswordChange={setConfirmPassword}
                                passwordRef={passwordInputRef}
                            />

                            <ExpertDeviceSettingsCard
                                retainMnemonic={retainMnemonic}
                                onRetainMnemonicChange={setRetainMnemonic}
                            />
                        </div>

                        <div className="flex flex-col items-center gap-4 pt-4">
                            <div className="flex gap-4 w-full">
                                <Button
                                    type="button"
                                    variant="secondary"
                                    onClick={() => setWizardStep('confirm_seed')}
                                    className="flex-1 py-4 rounded-2xl gap-2"
                                >
                                    <ArrowLeft size={18} /> {t('profile.back')}
                                </Button>
                                <Button
                                    type="submit"
                                    disabled={
                                        isLoading ||
                                        !password ||
                                        password.length < 8 ||
                                        password !== confirmPassword
                                    }
                                    data-testid="onboarding-finish-button"
                                    className="flex-[2] py-5 rounded-3xl shadow-premium-lg text-lg gap-3"
                                >
                                    {isLoading ? (
                                        <RefreshCw className="animate-spin" size={24} />
                                    ) : (
                                        <Fingerprint size={24} />
                                    )}
                                    {isLoading ? t('profile.creating') : t('profile.create')}
                                </Button>
                            </div>
                            <p className="text-[10px] font-bold text-theme-light flex items-center gap-2">
                                <Lock size={12} /> {t('profile.dataEncrypted')}
                            </p>
                        </div>
                    </form>
                );
        }
    };

    return (
        <AuthLayout maxWidth="max-w-2xl">
            <div className="flex items-center justify-center gap-3 sm:gap-6">
                <img
                    src={logo}
                    alt="Human Money Logo"
                    className="w-12 h-12 sm:w-20 sm:h-20 object-contain drop-shadow-sm"
                />
                <div className="text-left space-y-0 sm:space-y-0.5">
                    <h1 className="text-2xl sm:text-4xl font-black text-theme-primary tracking-tighter leading-none">
                        HUMAN MONEY
                    </h1>
                    <p className="text-[9px] sm:text-[10px] font-black uppercase tracking-[0.4em] text-theme-light">
                        {t('profile.createNewProfile')}
                    </p>
                </div>
            </div>

            {activeSocialSession &&
                activeSocialSession.sessionMode !== 'reset_local_password' &&
                onSwitchToRestore && (
                    <ResumeSocialRecoveryBanner
                        session={activeSocialSession}
                        bannerTestId="create-profile-resume-social-banner"
                        buttonTestId="create-profile-resume-social-btn"
                        onResume={() => onSwitchToRestore('social')}
                    />
                )}

            {renderContent()}

            {feedbackMsg && !isLoading && (
                <div
                    data-testid="create-profile-feedback"
                    className={`p-4 rounded-2xl border flex items-center gap-3 ${
                        feedbackType === 'success'
                            ? 'bg-emerald-50 border-emerald-200 animate-in fade-in duration-300'
                            : 'bg-rose-50 border-rose-100 animate-in shake duration-500'
                    }`}
                >
                    {feedbackType === 'success' ? (
                        <CheckCircle2 className="text-emerald-600 shrink-0" size={18} />
                    ) : (
                        <AlertTriangle className="text-rose-500 shrink-0" size={18} />
                    )}
                    <p
                        className={`text-sm font-bold leading-tight ${
                            feedbackType === 'success' ? 'text-emerald-800' : 'text-rose-800'
                        }`}
                    >
                        {feedbackMsg}
                    </p>
                </div>
            )}
        </AuthLayout>
    );
}
