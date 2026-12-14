/** The mark of a thread that has an open page: running while its background work goes on, as its head says. Where no page of the thread is open it is the plain mark. */
import { useTranslation } from 'react-i18next';
import { usePublishedBackgroundWorking, withBackgroundWork } from '@/features/thread/backgroundWorking';
import { usePublishedMachineAway, withMachineAway } from '@/features/thread/machineAway';
import { ThreadStateIcon } from '@/ui/ThreadState';

export function WorkingThreadStateIcon({ threadId, display, label, className, glyphRef }: { threadId: string } & React.ComponentProps<typeof ThreadStateIcon>) {
  const { t } = useTranslation();
  const working = usePublishedBackgroundWorking(threadId);
  const away = usePublishedMachineAway(threadId);
  const shown = withMachineAway(withBackgroundWork(display, working), away);
  return <ThreadStateIcon display={shown} label={away && shown !== display ? t('machineAway.state') : working !== null && shown !== display ? t('thread.header.workingInBackground') : label} className={className} glyphRef={glyphRef} />;
}
