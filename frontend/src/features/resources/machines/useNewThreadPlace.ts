/** The place a "New thread here" starts in, from a screen that has none: the topic or project the person was last in, where they may still start work. */
import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';

import { nodeQuery } from '@/api/nodes';
import { devicePlace } from '@/features/navigation/lastPlace';
import { type PlaceRef, placeOfNode } from '@/features/navigation/places';
import { canCreateIn } from '@/lib/permissions';

export function useNewThreadPlace(enabled: boolean): PlaceRef | null {
  const id = useMemo(() => (enabled ? devicePlace()?.node_id ?? null : null), [enabled]);
  const node = useQuery({ ...nodeQuery(id ?? ''), enabled: id !== null }).data;
  if (node === undefined || (node.kind !== 'topic' && node.kind !== 'project') || node.archived || !canCreateIn(node.kind, node.access)) return null;
  return placeOfNode(node);
}
