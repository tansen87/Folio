import { XIcon } from 'lucide-react';
import { useState } from 'react';
import { useShallow } from 'zustand/shallow';

import { SearchInput } from '@/components/custom/search';
import { TabItemProps } from '@/components/PageTabs';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { Container } from '@/pages/sidebar/Favorite';
import { useTabsStore } from '@/stores/tabs';

export function Node({
  tab,
  onRemove,
  activate,
  onClick,
}: TabItemProps & { activate: boolean; onClick: () => void }) {
  return (
    <div
      className={cn(
        'flex items-center justify-between h-6 min-w-0 hover:bg-accent',
        activate ? 'bg-accent' : null,
      )}
      onClick={onClick}
    >
      <div className="px-1 truncate font-mono">{tab.displayName}</div>
      <Button
        variant="ghost"
        size="icon"
        className={cn('rounded-lg size-5 visible ml-1', 'hover:bg-selection')}
        onPointerDown={(e) => {
          e.stopPropagation();
          onRemove?.(tab.id);
        }}
      >
        <XIcon className="size-5 p-0.5" />
      </Button>
    </div>
  );
}

export function VerticalTabs() {
  const { activateTab, removeTab, tabObj, ids, currentId } = useTabsStore(
    useShallow((s) => ({
      activateTab: s.active,
      removeTab: s.remove,
      removeOtherTab: s.removeOther,
      tabObj: s.tabs,
      currentId: s.currentId,
      ids: s.ids,
    })),
  );
  const [searchText, setSearchText] = useState('');

  const filteredIds = ids.filter((id) => {
    if (!searchText.trim()) return true;
    const tab = tabObj?.[id];
    return tab?.displayName?.toLowerCase().includes(searchText.toLowerCase());
  });

  return (
    <Container title="Tabs">
      <div className="-mt-px">
        <SearchInput
          placeholder="Search tabs..."
          value={searchText}
          onChange={(e) => setSearchText(e.target.value)}
        />
      </div>
      {filteredIds.map((id, _i) => {
        return (
          <Node
            key={id}
            tab={tabObj?.[id]}
            onRemove={removeTab}
            activate={id == currentId}
            onClick={() => {
              activateTab(id);
            }}
          />
        );
      })}
    </Container>
  );
}
