/** The place a "New thread here" starts in, from a screen that has none: the topic or project the person was last in, where they may still start work. */
import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';

import { nodeQuery } from '@/api/nodes';
import { devicePlace } from '@/features/navigation/lastPlace';
import { type PlaceRef, placeOfNode } from '@/features/navigation/places';
import { canCreateIn, holds } from '@/lib/permissions';

export function useNewThreadPlace(enabled: boolean): PlaceRef | null {
  const id = useMemo(() => (enabled ? devicePlace()?.node_id ?? null : null), [enabled]);
  const node = useQuery({ ...nodeQuery(id ?? ''), enabled: id !== null }).data;
  if (node === undefined || (node.kind !== 'topic' && node.kind !== 'project') || node.archived || !canCreateIn(node.kind, node.access)) return null;
  return placeOfNode(node);
}

/** Where a first project is made, for a person with no place to start a thread in: the org that is their own home. */
export function useNewProjectPlace(enabled: boolean, homeId: string): PlaceRef | null {
  const node = useQuery({ ...nodeQuery(homeId), enabled: enabled && homeId !== '' }).data;
  if (node?.kind !== 'org' || node.archived || !holds(node.access, 'org.interact')) return null;
  return placeOfNode(node);
}
