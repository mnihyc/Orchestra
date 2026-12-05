/** The native approval and sandbox choices share their reader, offered bounds and revision-guarded writer. */
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { Check, ChevronDown, Lock } from 'lucide-react';
import { type ReactNode, useId, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { client } from '@/api/client';
import { settingsKey } from '@/api/settings';
import { setThreadSetting, threadKeys } from '@/api/threads';
import { reportedMode, type ModeKind } from '@/features/composer/nativeModes';
import { useRunsWith } from '@/features/composer/runsWith';
import { fittedWords } from '@/features/composer/SandboxShortfall';
import { approvalUnavailableWords } from '@/features/composer/approvalAvailability';
import { AutoApprovalCheckAction, AutoCheckHostLead } from '@/features/composer/AutoApprovalCheck';
import { DisabledBuildFeatures } from '@/features/resources/agents/ProgramBuild';
import { programNameIn } from '@/features/resources/programNames';
import { nativeChangeValue } from '@/features/timeline/items/Marker';
import { useCompactControls } from '@/features/workbench/Narrow';
import type { ApprovalChoiceReason, ApprovalChoiceRequirement, ResolvedSetting, Thread, ThreadParameters } from '@/generated/api-types';
import { offeredChoice } from '@/i18n/choices';
import { holds } from '@/lib/permissions';
import { useFormatContext } from '@/lib/appearance';
import { formatExact } from '@/lib/time';
import { useThreadPart } from '@/realtime/stores/thread';
import { refreshThread } from '@/realtime/live';
import { Button } from '@/ui/Button';
import { Choice } from '@/ui/Choice';
import { cx } from '@/ui/cx';
import { ErrorAlert } from '@/ui/ErrorState';
import { FactDisclosureBody } from '@/ui/FactDisclosure';
import { ReadFeedback } from '@/ui/ReadFeedback';
import { Popover } from '@/ui/Popover';
import { Tooltip } from '@/ui/Tooltip';

export type NativeApprovalMode = 'ask' | 'on_request' | 'auto' | 'bypass';
export function isApprovalMode(value: string): value is NativeApprovalMode {
  return value === 'ask' || value === 'on_request' || value === 'auto' || value === 'bypass';
}
/** The same approval control in the composer and the Parameters entry point. The sandbox is its second level: one row at the foot of the list that opens the sandbox's own choices. */
export function ApprovalModePicker(props: { thread: Thread; readOnly?: boolean; sandbox?: ReactNode }) {
  return <NativeModePicker {...props} kind="approval" />;
}
export function ConfinementPicker(props: { thread: Thread; readOnly?: boolean }) {
  return <NativeModePicker {...props} kind="sandbox" />;
}

function NativeModePicker({ thread, readOnly = false, kind, sandbox }: { thread: Thread; readOnly?: boolean; kind: ModeKind; sandbox?: ReactNode }) {
  const compact = useCompactControls();
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const descriptionId = useId();
  const [open, setOpen] = useState(false);
  const manages = !readOnly && !thread.archived && thread.side_of === null && holds(thread.access, 'thread.manage');
  // The closed chip uses its compact opening facts; the list reads its own writable choices.
  const runs = useRunsWith(thread, open);
  const settingKey = kind === 'approval' ? 'approval.mode' : 'sandbox.mode';
  const setting = runs.settings?.find((entry) => entry.key === settingKey);
  const compactModes = runs.parameters?.composer;
  // Nobody set the tool access and its default cannot be enforced here: the level in use is the one the server fitted.
  const fitted = kind === 'sandbox' ? compactModes?.sandbox_fitted ?? null : null;
  const raw = kind === 'approval' ? runs.parameters?.approval_mode : fitted?.fitted ?? (setting === undefined ? compactModes?.sandbox_mode : setting.value);
  const mode = typeof raw === 'string' ? raw : undefined;
  const title = t(kind === 'approval' ? 'composer.mode.title' : 'composer.confinement.title');
  const copy = (value: string) => offeredChoice(t, kind === 'approval' ? 'approvalMode' : 'sandboxLevel', value)
    ?? { name: value, description: t('composer.mode.nativeChoice') };
  const options = kind === 'approval' ? (runs.parameters?.approval_modes ?? setting?.available_values ?? []) : (setting?.available_values ?? []);
  const choices = kind === 'approval' && runs.parameters?.approval_choices !== undefined && runs.parameters.approval_choices !== null
    ? runs.parameters.approval_choices : options.map((mode) => ({ mode, available: true, reason: null, requirement: null, check: null }));
  const autoChoice = runs.parameters?.approval_choices?.find((choice) => choice.mode === 'auto');
  const unavailable = kind === 'approval' && mode === 'auto' && (autoChoice === undefined ? compactModes?.auto_unavailable === true : !autoChoice.available);
  const words = unavailable ? t('composer.approvalUnavailable.storedAuto') : mode === undefined ? t('composer.mode.checking') : copy(mode).name;
  const refusalWords = (reason: ApprovalChoiceReason | null) => {
    return approvalUnavailableWords(reason, t) ?? t('factDisclosure.notReported');
  };
  const requirementWords = (requirement: ApprovalChoiceRequirement | null) => {
    if (requirement === null || requirement === 'auto_check') return undefined;
    const words = { native_reviewer: 'composer.approvalRequirements.reviewer', reviewer_use: 'composer.approvalRequirements.reviewerUse',
      policy_allowance: 'composer.approvalRequirements.policy', agent_build: 'composer.approvalRequirements.build' } as const;
    return t(words[requirement]);
  };
  const locked = setting?.locked_by;
  const inherited = setting !== undefined ? setting.source.scope !== 'thread'
    : kind === 'approval' ? compactModes?.approval_default === true : compactModes?.sandbox_default === true;
  const report = useThreadPart(thread.id, (view) => reportedMode(view, thread.current_segment_id, kind));
  const divergence = report?.marker === 'harness_changed' && report.data.diverged ? report.data : null;
  const choose = useMutation({
    onMutate: runs.clearRefusal,
    mutationFn: async (next: string) => {
      if (!manages || !runs.ready || setting?.writable !== true || (setting.not_applicable_reason !== null && setting.not_applicable_reason !== undefined) || locked !== null || !options.includes(next)) return;
      const author = client.session.getState();
      const confirmed = await setThreadSetting(thread.id, settingKey, { value: next, expected_revision: setting.own?.revision ?? 0 });
      const now = client.session.getState();
      if (now.userId !== author.userId || now.readerVersion !== author.readerVersion || now.status !== author.status) return;
      const prior = queryClient.getQueryData<ResolvedSetting[]>(settingsKey(thread.id))?.find((entry) => entry.key === confirmed.key);
      if ((prior?.own?.revision ?? 0) > (confirmed.own?.revision ?? 0)) return;
      queryClient.setQueryData<ResolvedSetting[]>(settingsKey(thread.id), (held) => held?.map((entry) => entry.key === confirmed.key
        ? { ...confirmed, available_values: confirmed.available_values ?? entry.available_values } : entry));
      if (typeof confirmed.value === 'string') {
        const confirmedMode = confirmed.value;
        queryClient.setQueryData<ThreadParameters>(threadKeys.parameters(thread.id), (held) => held === undefined ? held : {
          ...held, ...(kind === 'approval' ? { approval_mode: confirmedMode } : {}),
          composer: held.composer === null || held.composer === undefined ? held.composer : { ...held.composer,
            ...(kind === 'approval' ? { approval_default: confirmed.source.scope !== 'thread' }
              : { sandbox_mode: confirmedMode, sandbox_default: confirmed.source.scope !== 'thread' }) },
        });
      }
    },
    onError: (error) => runs.refuse(error),
    onSuccess: () => setOpen(false),
  });
  const writable = manages && runs.ready && setting?.writable === true && (setting.not_applicable_reason === null || setting.not_applicable_reason === undefined) && locked === null && !choose.isPending;
  const build = thread.binding?.program?.build;
  const reason = readOnly ? t('composer.row.readOnly') : !manages ? t(kind === 'approval' ? 'composer.mode.readOnly' : 'composer.confinement.readOnly', { who: thread.owner.display_name })
    : setting?.not_applicable_reason ?? (locked !== undefined && locked !== null ? t('composer.mode.locked', { place: locked.node?.name ?? t('composer.mode.placeAbove') })
      : setting !== undefined && !setting.writable ? t(kind === 'approval' ? 'composer.mode.readOnly' : 'composer.confinement.readOnly', { who: thread.owner.display_name }) : null);
  const blocked = reason ?? (choose.isPending ? t('composer.mode.saving') : (runs.failed !== null && runs.failed !== undefined) ? t('composer.mode.unavailable') : t('composer.mode.checking'));
  const fittedWhy = fitted === null ? undefined : fittedWords(t, fitted, thread.environment?.name);
  const unbound = thread.binding === null;
  // Where the program holds another mode than the setting, the chip reads the mode in force and its tooltip says what was set.
  const formats = useFormatContext();
  const shown = divergence === null ? words : nativeChangeValue(divergence.change, divergence.value, t, true);
  const inForce = divergence === null ? undefined : t('composer.mode.lastReported', { program: divergence.program, mode: nativeChangeValue(divergence.change, divergence.value, t), time: formatExact(divergence.reported_at, formats) });
  const label = t(kind === 'approval' ? 'composer.mode.label' : 'composer.confinement.label', { mode: shown });
  return <span className="inline-flex min-w-0 max-w-full items-center gap-1" data-native-mode={kind}>
    <Popover label={title} open={open} onOpenChange={setOpen} side="top" trigger={
      <Button size="sm" variant="ghost" bounded disabled={unbound} reason={unbound ? t('composer.row.unbound') : reason ?? fittedWhy ?? inForce ?? (inherited ? t(kind === 'approval' ? 'composer.mode.placeDefault' : 'composer.confinement.placeDefault') : undefined)}
        reasonMore={divergence === null || unbound ? undefined : t('composer.mode.setTo', { mode: words })} aria-label={label} data-native-mode-report={divergence === null ? undefined : ''}
        className={cx('min-w-0 max-w-full shrink!', compact ? 'gap-1 px-1 text-xs' : 'gap-2 px-2 text-sm', divergence !== null && 'text-warning')}>
        <span className="min-w-0 truncate">{shown}</span>{inherited && <span className="min-w-0 truncate text-xs text-text-subtle @max-sm/composer:hidden" data-mode-default>{t(kind === 'approval' ? 'composer.mode.placeDefault' : 'composer.confinement.placeDefault')}</span>}
        <ChevronDown className={cx('size-4 shrink-0', compact && 'hidden')} aria-hidden />
      </Button>
    }>
      <div className="flex max-w-(--container-form) flex-col gap-2" data-approval-mode={kind}>
        {kind === 'approval' && build !== undefined && build !== null && <DisabledBuildFeatures build={build} name={programNameIn(thread.binding?.agent, i18n.resolvedLanguage ?? i18n.language) ?? undefined} />}
        {reason !== null && <p className="flex items-center gap-1 text-xs text-text-muted"><Lock aria-hidden />{reason}</p>}
        {choices.length === 0 && <p className="text-sm text-text-muted">{t(kind === 'approval' ? 'composer.mode.notOffered' : 'composer.confinement.notOffered')}</p>}
        <ul className="flex flex-col gap-1">
          {choices.map((choice) => <li key={choice.mode}><Choice {...copy(choice.mode)} description={choice.available ? copy(choice.mode).description : refusalWords(choice.reason)} id={`${descriptionId}-${choice.mode}`} compact>{(content, control) =>
            <Tooltip content={!choice.available ? refusalWords(choice.reason) : writable ? copy(choice.mode).description : blocked}><button {...control} type="button" disabled={!writable || !choice.available} aria-description={!choice.available ? refusalWords(choice.reason) : writable ? undefined : blocked} aria-pressed={choice.mode === mode}
              className="flex w-full items-start gap-2 rounded-md px-2 py-1 text-left enabled:hover:bg-bg-muted disabled:cursor-default"
              onClick={() => { if (choice.available && choice.mode !== mode) choose.mutate(choice.mode); }}>
              <span className="flex size-4 shrink-0 items-center justify-center text-accent-text">{choice.mode === mode && <Check aria-hidden />}</span>{content}
            </button></Tooltip>}</Choice>
            {!choice.available && choice.reason === 'auto_not_proven' && !choice.check && <span className="text-xs text-text-muted">{t('composer.approvalUnavailable.selectBuild')}</span>}
            {!choice.available && choice.requirement !== 'auto_check' && <FactDisclosureBody groups={[{ key: `approval-${choice.mode}`, facts: [{ key: 'required', label: t('composer.requirements.required'), value: requirementWords(choice.requirement) }] }]} />}
            {!choice.available && choice.check !== null && choice.check !== undefined && <AutoApprovalCheckAction target={choice.check} source={threadKeys.parameters(thread.id)} refresh={[settingsKey(thread.id), threadKeys.parameters(thread.id)]} onChecked={() => refreshThread(thread.id)} />}
            {!choice.available && choice.reason === 'auto_check_needs_host' && <AutoCheckHostLead />}
          </li>)}
        </ul>
        <p className="text-xs text-text-muted">{t('composer.mode.requestPolicies')}</p>
        {kind === 'approval' && runs.parameters?.approval_reviewer !== null && runs.parameters?.approval_reviewer !== undefined && <p className="text-xs text-text-muted">{t('inspector.parameters.reviewer', { model: runs.parameters.approval_reviewer.model })}</p>}
        {runs.refusal !== null && <p role="status" className="text-sm text-warning">{runs.refusal.name === null ? t('composer.mode.stale', { mode: words }) : t('composer.mode.changedBy', { name: runs.refusal.name, mode: words })}</p>}
        {choose.error !== null && runs.refusal === null && <ErrorAlert error={choose.error} />}
        <ReadFeedback reads={runs.reads} pending={runs.pending} />
        {sandbox !== undefined && <div className="flex border-t border-border pt-2" data-sandbox-level>{sandbox}</div>}
      </div>
    </Popover>
  </span>;
}
