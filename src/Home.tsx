import { useAtom, useAtomValue } from 'jotai';
import { BellIcon, DatabaseIcon, Trash2 } from 'lucide-react';
import { RefObject } from 'react';

import { Hidden } from '@/components/custom/hidden';
import { Content, Sidebar } from '@/components/Layout';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { useResize } from '@/hooks';
import classes from '@/hooks/resize.module.css';
import { cn } from '@/lib/utils';
import { Main } from '@/pages/main';
import { AiPanel } from '@/pages/sidebar/AiPanel';
import DBTree from '@/pages/sidebar';
import { activeSideAtom, ASide } from '@/pages/sidebar/aside';
import { Favorite, History } from '@/pages/sidebar/Favorite';
import { atomStore } from '@/stores';
import { sizeAtom } from '@/stores/app';
import { dbListAtom } from '@/stores/dbList';
import {
  clearNotificationsAtom,
  Notification,
  notificationsAtom,
} from '@/stores/notifications';
import { activeTabAtom, tabObjAtom } from '@/stores/tabs';
import { VerticalTabs } from './pages/sidebar/VerticalTabs';

function Home() {
  const [size, setSize] = useAtom(sizeAtom);
  const [activeSide] = useAtom(activeSideAtom);

  const [targetRefLeft, sizeLeft, actionLeft] = useResize(
    size,
    'left',
    setSize,
  );
  const activeAside = useAtomValue(activeSideAtom);
  const currentTabId = useAtomValue(activeTabAtom);
  const tabs = useAtomValue(tabObjAtom);
  const currentTab = currentTabId ? tabs[currentTabId] : null;
  const activeDbId = currentTab && 'dbId' in currentTab ? currentTab.dbId : undefined;

  return (
    <div className="h-screen max-h-screen p-0 m-0 flex flex-col">
      <div className="h-full p-0 m-0 flex-1 relative overflow-hidden">
        <ASide />
        <div
          ref={targetRefLeft as RefObject<HTMLDivElement>}
          className={cn(
            'h-full pl-9 top-0 absolute flex flex-row overflow-hidden',
            !activeSide ? 'hidden' : null,
          )}
          style={{ width: sizeLeft }}
        >
          <Sidebar>
            <Hidden display={activeAside == 'database'}>
              <DBTree />
            </Hidden>
            <Hidden display={activeAside == 'favorite'}>
              <Favorite />
            </Hidden>
            <Hidden display={activeAside == 'history'}>
              <History />
            </Hidden>
            <Hidden display={activeAside == 'tabs'}>
              <VerticalTabs />
            </Hidden>
            <Hidden display={activeAside == 'ai'}>
              <AiPanel dbId={activeDbId} />
            </Hidden>
          </Sidebar>
          <div className={classes.controls}>
            <div className={classes.resizeVertical} onMouseDown={actionLeft} />
          </div>
        </div>
        <Content
          className={!activeSide ? 'ml-9' : ''}
          style={!activeSide ? undefined : { marginLeft: sizeLeft }}
        >
          <Main />
        </Content>
      </div>
      <StatusBar />
    </div>
  );
}

const typeColor: Record<Notification['type'], string> = {
  success: 'text-green-500',
  error: 'text-red-500',
  info: 'text-blue-500',
  warning: 'text-yellow-500',
};

function formatTime(ts: number) {
  const d = new Date(ts);
  return d.toLocaleTimeString();
}

export function StatusBar() {
  const notifications = useAtomValue(notificationsAtom);
  const dbList = useAtomValue(dbListAtom);

  const dbCount = dbList.length;

  return (
    <footer className="w-full h-6 min-h-6 border-t flex flex-row justify-between items-center px-2 text-xs text-muted-foreground">
      <div className="flex items-center gap-4">
        <div className="flex items-center gap-1.5">
          <DatabaseIcon className="size-3" />
          <span>
            {dbCount} database{dbCount !== 1 ? 's' : ''}
          </span>
        </div>
      </div>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button className="relative p-0.5 hover:bg-muted rounded">
            <BellIcon className="size-4" />
            {notifications.length > 0 && (
              <span className="absolute -top-1 -right-1 size-2 bg-red-500 rounded-full" />
            )}
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="end"
          className="w-80 max-h-96 overflow-y-auto"
        >
          {notifications.length === 0 ? (
            <div className="px-3 py-2 text-sm text-muted-foreground">
              No notifications
            </div>
          ) : (
            <>
              <div className="flex items-center justify-between px-3 py-1.5 border-b">
                <span className="text-xs font-medium text-muted-foreground">
                  Notifications ({notifications.length})
                </span>
                <button
                  className="text-xs text-muted-foreground hover:text-foreground flex items-center gap-1"
                  onClick={() => atomStore.set(clearNotificationsAtom)}
                >
                  <Trash2 className="size-3" />
                  Clear
                </button>
              </div>
              {notifications.map((n) => (
                <DropdownMenuItem
                  key={n.id}
                  className="flex flex-col items-start gap-0.5 px-3 py-2 cursor-default"
                >
                  <div className="flex items-center gap-2 w-full">
                    <span
                      className={cn(
                        'size-2 rounded-full shrink-0',
                        typeColor[n.type],
                        n.type === 'success' && 'bg-green-500',
                        n.type === 'error' && 'bg-red-500',
                        n.type === 'info' && 'bg-blue-500',
                        n.type === 'warning' && 'bg-yellow-500',
                      )}
                    />
                    <span className="text-xs text-muted-foreground ml-auto">
                      {formatTime(n.timestamp)}
                    </span>
                  </div>
                  <span className="text-sm break-words w-full">
                    {n.message}
                  </span>
                </DropdownMenuItem>
              ))}
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
    </footer>
  );
}

export default Home;
