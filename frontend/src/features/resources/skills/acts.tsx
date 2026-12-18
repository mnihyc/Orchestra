/** What can be done with a skill, said once for its row in the list and for its own page: upload a version, move, duplicate, copy its link, share, delete and clean up, each only where the reader may. */
import { useMutation } from '@tanstack/react-query';
import { Trash2, Upload } from 'lucide-react';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';

import { deleteSkill } from '@/api/skills';
import { homeMoveEntries } from '@/features/duplicate/move';
import { resourceDuplicateEntries } from '@/features/duplicate/target';
import { copyLinkAct, entriesOf, managedAct, shareAct, type Act } from '@/features/resources/acts';
import type { useResourceCleanup } from '@/features/storage/acts';
import { ApplicationTip } from '@/features/storage/Impact';
import type { Skill, SkillListRow } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import { adminSpec } from '@/ui/AdminAct';
import { ConfirmDialog } from '@/ui/ConfirmDialog';
import type { MenuEntry } from '@/ui/Menu';

/** A skill as the list reads it, or as its page does. */
export type SkillRow = SkillListRow | Skill;

/** What the acts do when chosen: the page and the list each keep their own dialogs and say how they are opened. */
export interface SkillHandlers {
  /** The row's way to the page; the page itself has none. */
  open: Act | null;
  /** Opens the dialog that uploads a version. */
  addVersion: () => void;
  /** Opens the question that deletes the skill. */
  remove: () => void;
}

/** The acts of one skill and the entries of its menu, the same on its row and on its page; a draft being open holds Move and Duplicate back. */
export function skillActs(t: TFunction, skill: SkillRow, handlers: SkillHandlers, cleanup: ReturnType<typeof useResourceCleanup>, draft = false): { addVersion: Act | null; entries: MenuEntry[] } {
  const manage = holds(skill.access, 'skill.manage');
  const guarded = (act: Act) => managedAct(act, manage, t('resources.act.manageRequired'));
  const addVersion = guarded({ id: 'add-version', label: t('resourceDetails.skill.upload'), icon: <Upload aria-hidden />, run: handlers.addVersion });
  const remove = guarded({ id: 'delete', label: t('resourceDetails.remove'), icon: <Trash2 aria-hidden />, danger: true, run: handlers.remove });
  return {
    addVersion,
    entries: [
      ...homeMoveEntries(t, 'skill', skill, { draft }),
      ...resourceDuplicateEntries(t, 'skill', skill, { draft }),
      ...entriesOf([handlers.open], [addVersion], [copyLinkAct(t, { kind: 'skill', id: skill.id }), shareAct(t, { kind: 'skill', id: skill.id, name: skill.name }, skill.access)], [remove], [cleanup.act({ kind: 'skill', id: skill.id }, manage)]),
    ],
  };
}

/** The question that deletes a skill: the same from its row and from its page. */
export function DeleteSkill({ skill, onClose, onDeleted }: { skill: SkillRow; onClose: () => void; onDeleted: () => void }) {
  const { t } = useTranslation();
  const remove = useMutation({ mutationFn: () => deleteSkill(skill.id), onSuccess: onDeleted });
  return (
    <ConfirmDialog admin={adminSpec(skill, 'skill.manage')} open onOpenChange={(next) => { if (!next) onClose(); }} title={t('resourceDetails.removeTitle', { name: skill.name })} confirmLabel={t('resourceDetails.remove')} danger
      pending={remove.isPending} error={remove.error} onConfirm={() => remove.mutate()}>
      <span className="flex min-w-0 flex-col gap-2"><span>{t('resourceDetails.skill.removeHelp')}</span><ApplicationTip target={{ object: { kind: 'skill', id: skill.id }, model_id: null }} kind="delete" /></span>
    </ConfirmDialog>
  );
}
