/** The round button that floats over the conversation's bottom right corner, above the composer, and goes to the end of the conversation, with the count of rows that came below while the reader was elsewhere. It floats (as in Claude Code and VS Code) so that showing and hiding it never changes the conversation's height: a row of its own would move every line when the reader reaches the end. At the reading column's right it stands clear of the centred fold lines. */
import { ArrowDown } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { IconButton } from '@/ui/IconButton';

export function FollowButton({ away, onClick }: { away: number; onClick: () => void }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const name = away > 0 ? t('timeline.newBelow', { count: away }) : t('timeline.jump');
  return (
    <div className="pointer-events-none absolute inset-x-0 bottom-3 z-(--layer-sticky) flex justify-center px-4" data-follow-row>
      <div className="flex w-full max-w-(--reading-width) justify-end">
        <span className="pointer-events-auto relative">
          <IconButton variant="secondary" label={name} icon={<ArrowDown aria-hidden />} className="rounded-full shadow-md" onClick={onClick} data-follow-button />
          {away > 0 && <span aria-hidden className="pointer-events-none absolute -top-1 -right-1 min-w-5 rounded-full bg-accent-solid px-1 text-center text-xs leading-5 text-text-on-accent">{formatNumber(away, locale)}</span>}
        </span>
      </div>
    </div>
  );
}
