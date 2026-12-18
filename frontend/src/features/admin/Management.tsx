/** The frame of Management: who may be here, the list of its sections, and the section in view with its name and what it is for.
 *
 * Management is for a system admin. Anybody else never meets its entry, and a direct address shows
 * the refusal, in words, with what it needs. For an admin the sections stand in a list at the side
 * (the same destinations use a select below 600px); each is its own chunk, drawn when it is first
 * opened, and a section that fails to arrive or to draw says so in its own place, with a way to try
 * again, while the list and everything else go on.
 */
import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ShieldUser } from 'lucide-react';
import { type ReactNode, Suspense } from 'react';
import { useTranslation } from 'react-i18next';

import { meQuery } from '@/api/auth';
import { AdminModeEnableAction, useAdminMode } from '@/features/access/AdminMode';
import { isSection, sectionOf, type SectionId, type SectionProps } from '@/features/admin/sections';
import { Storage } from '@/features/admin/Storage';
import { BODIES } from '@/features/admin/sectionBodies';
import { useArrived } from '@/features/files/lazy';
import { useFrameReady } from '@/shell/FrameReadiness';
import { SettingsFrame } from '@/features/settings/Frame';
import { managementSections } from '@/features/settings/navigation';
import { Page, PageHeader } from '@/shell/Page';
import { useScreenHeading } from '@/shell/screen';
import { Button } from '@/ui/Button';
import { EmptyState } from '@/ui/EmptyState';
import { ErrorBoundary } from '@/ui/ErrorBoundary';
import { ErrorState } from '@/ui/ErrorState';
import { SkeletonRows } from '@/ui/Skeleton';

/** What a person who is no system admin reads at the address of Management. */
function Refusal() {
  const { t } = useTranslation();
  return (
    <EmptyState
      className="h-full"
      titleAs="h1"
      icon={<ShieldUser aria-hidden />}
      title={t('admin.refusal.title')}
      description={t('admin.refusal.lead')}
      action={
        <Button asChild>
          <Link to="/">{t('admin.refusal.home')}</Link>
        </Button>
      }
    />
  );
}

export interface ManagementProps extends SectionProps {
  /** The segment of the address; anything that is no section is no screen, and the route has refused it before. */
  section: string;
  onSection: (section: SectionId) => void;
}

export function Management({ section, search, onSearch }: ManagementProps) {
  const { t } = useTranslation();
  const me = useQuery(meQuery);
  const mode = useAdminMode();
  const ready = useFrameReady();
  const id: SectionId = isSection(section) ? section : 'overview';
  const { icon: Icon } = sectionOf(id);
  const body = id === 'storage' ? null : BODIES[id];
  // The section is drawn once its code is here, and a skeleton of Management's own stands in its place until then: through Suspense's
  // fallback the section came 300 ms after the fallback (React holds the reveal back), though its code had long arrived.
  const arrived = useArrived(body);
  const allowed = me.data?.is_system_admin === true && mode.data?.as_admin === true;
  // The title bar: Management, then the section in view; the way back to the first section is its first step.
  useScreenHeading(
    allowed
      ? { title: t(`admin.sections.${id}.title`), icon: Icon, trail: [{ label: t('admin.title'), to: '/admin/overview' }] }
      : { title: t('admin.title'), icon: ShieldUser },
  );

  if (me.isPending) return <SkeletonRows read={me} className="p-6" rows={4} />;
  if (me.isError) return <ErrorState error={me.error} retrying={me.isRefetching} onRetry={() => void me.refetch()} />;
  if (!me.data.is_system_admin) return <Refusal />;
  const checkingStorage = id === 'storage' && (mode.isPending || (!ready && allowed));
  if (!checkingStorage) {
    if (mode.isPending) return <SkeletonRows read={mode} className="p-6" rows={4} />;
    if (mode.isError) return <ErrorState error={mode.error} onRetry={() => void mode.refetch()} />;
    if (!mode.data.as_admin) return <Page><PageHeader title={t('admin.title')} /><div className="flex flex-wrap items-center gap-2"><AdminModeEnableAction /></div></Page>;
  }

  const frame = (body: ReactNode) => (
    <SettingsFrame title={t(`admin.sections.${id}.title`)} lead={id === 'tokens' ? undefined : t(`admin.sections.${id}.lead`)}
      label={t('admin.nav.label')} current={id} items={managementSections(t)}>
      <div data-management-content>
        <ErrorBoundary resetKey={id} fallback={(error, retry) => <ErrorState error={error} onRetry={retry} />}>
          <Suspense fallback={<SkeletonRows rows={6} />}>{body}</Suspense>
        </ErrorBoundary>
      </div>
    </SettingsFrame>
  );
  if (id === 'storage') {
    return <Storage confirmSession={checkingStorage} frame={checkingStorage
      ? (body) => <Page><PageHeader title={t('admin.sections.storage.title')} />{body}</Page>
      : frame} />;
  }
  const Body = BODIES[id];
  return frame(arrived ? <Body search={search} onSearch={onSearch} /> : <SkeletonRows rows={6} />);
}
