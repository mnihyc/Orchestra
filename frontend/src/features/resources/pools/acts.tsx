/** What can be done with a pool from its row in the list: open, edit, duplicate, move its home, share, copy its link, try it again now and delete, each only where the reader may.
 * They are the acts of the pool's own page, through the same dialogs (`PoolDialog`, `PoolHomeDialog`, `DeletePool`) and the same write (`recoverPool`). */
import { useQueryClient } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { ArrowRight, Copy, FolderInput, Pencil, RotateCw, Trash2 } from 'lucide-react';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { readPoolAfterWrite, recoverPool } from '@/api/pools';
import { copyLinkAct, entriesOf, managedAct, shareAct, type Act, type ListActs, type RowActs } from '@/features/resources/acts';
import { useResourceCleanup } from '@/features/storage/acts';
import type { Pool } from '@/generated/api-types';
import { useActKey } from '@/lib/forms';
import { holds } from '@/lib/permissions';
import { useErrorText } from '@/ui/errorText';
import { toast } from '@/ui/Toast';
import { DeletePool } from './Delete';
import { PoolHomeDialog } from './Home';
import { PoolDialog } from './PoolDialog';

export function usePoolActs(): ListActs<Pool> {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const cache = useQueryClient();
  const key = useActKey();
  const cleanup = useResourceCleanup();
  const fail = useErrorText();
  const [asked, setAsked] = useState<{ what: 'edit' | 'copy' | 'move' | 'delete'; pool: Pool } | null>(null);
  const tryAgain = (pool: Pool) => {
    void (async () => {
      await recoverPool(pool.id, pool.revision, key({ expected_revision: pool.revision }));
      await readPoolAfterWrite(cache, pool.id);
    })().then(
      () => toast({ tone: 'success', title: t('pools.triedAgain', { name: pool.name }) }),
      (error: unknown) => toast({ tone: 'danger', title: t('pools.notTriedAgain', { name: pool.name }), description: fail(error).message }),
    );
  };
  const actsOf = (pool: Pool): RowActs => {
    const manage = holds(pool.access, 'pool.manage');
    const guarded = (act: Act) => managedAct(act, manage, t('resources.act.manageRequired'));
    const open: Act = { id: 'open', label: t('resources.act.open'), icon: <ArrowRight aria-hidden />, run: () => void navigate({ to: '/resources/pools/$id', params: { id: pool.id } }) };
    const edit = guarded({ id: 'edit', label: t('resources.act.editButton'), icon: <Pencil aria-hidden />, run: () => setAsked({ what: 'edit', pool }) });
    const duplicate = managedAct({ id: 'duplicate', label: t('duplicate.now'), icon: <Copy aria-hidden />, run: () => setAsked({ what: 'copy', pool }) }, holds(pool.access, 'pool.view'), t('duplicate.readRequired'));
    const move = guarded({ id: 'move-home', label: t('pools.moveHome'), icon: <FolderInput aria-hidden />, run: () => setAsked({ what: 'move', pool }) });
    const again = guarded({ id: 'recover', label: t('pools.recover'), icon: <RotateCw aria-hidden />, run: () => tryAgain(pool) });
    const remove = guarded({ id: 'delete', label: t('resources.act.delete'), icon: <Trash2 aria-hidden />, danger: true, run: () => setAsked({ what: 'delete', pool }) });
    return {
      busy: false,
      primary: manage ? edit ?? open : open,
      keys: {},
      entries: entriesOf([open], [edit, duplicate, move], [again], [shareAct(t, { kind: 'pool', id: pool.id, name: pool.name }, pool.access), copyLinkAct(t, { kind: 'pool', id: pool.id })], [remove], [cleanup.act({ kind: 'pool', id: pool.id }, manage)]),
    };
  };
  return {
    name: (pool) => pool.name,
    of: actsOf,
    dialogs: (
      <>
        {cleanup.dialogs}
        {asked?.what === 'edit' && <PoolDialog pool={asked.pool} onClose={() => setAsked(null)} />}
        {asked?.what === 'copy' && <PoolDialog copy={asked.pool} onClose={() => setAsked(null)} onCreated={(id) => void navigate({ to: '/resources/pools/$id', params: { id } })} />}
        {asked?.what === 'move' && <PoolHomeDialog pool={asked.pool} onClose={() => setAsked(null)} />}
        {asked?.what === 'delete' && <DeletePool pool={asked.pool} onClose={() => setAsked(null)} onDeleted={() => setAsked(null)} />}
      </>
    ),
  };
}
