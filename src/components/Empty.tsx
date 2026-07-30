import { DatabaseIcon, FileIcon, FolderIcon, InboxIcon } from 'lucide-react';

interface EmptyProps {
  icon?: 'database' | 'file' | 'folder' | 'inbox';
  title?: string;
  description?: string;
  action?: React.ReactNode;
}

const iconMap = {
  database: DatabaseIcon,
  file: FileIcon,
  folder: FolderIcon,
  inbox: InboxIcon,
};

export const Empty = ({
  icon = 'inbox',
  title = 'No data',
  description = 'No items to display',
  action,
}: EmptyProps) => {
  const Icon = iconMap[icon];

  return (
    <div className="flex flex-col items-center justify-center h-full select-none">
      <div className="flex flex-col items-center gap-4">
        <div className="rounded-full bg-muted p-6">
          <Icon className="size-10 text-muted-foreground" />
        </div>
        <div className="text-center space-y-2">
          <h3 className="text-lg font-medium">{title}</h3>
          <p className="text-sm text-muted-foreground max-w-sm">
            {description}
          </p>
        </div>
        {action && <div className="mt-2">{action}</div>}
      </div>
    </div>
  );
};
