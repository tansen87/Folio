import { PropsWithChildren } from 'react';

import { cn } from '@/lib/utils';

export const Hidden = ({
  display,
  children,
  className,
}: PropsWithChildren<{ display: boolean; className?: string }>) => (
  <div className={cn('size-full', className, display ? '' : 'hidden')}>
    {children}
  </div>
);
