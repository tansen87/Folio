import { IconDatabasePlus } from '@tabler/icons-react';
import * as dialog from '@tauri-apps/plugin-dialog';
import { UseFormReturn } from 'react-hook-form';

import { TooltipButton } from '@/components/custom/button';
import { Button } from '@/components/ui/button';
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from '@/components/ui/form';
import { Input } from '@/components/ui/input';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { DialectConfig, useDBListStore } from '@/stores/dbList';
import { TreeNode } from '@/types';
import { nanoid } from 'nanoid';

type DatabaseFormProps = {
  form: UseFormReturn<DialectConfig>;
  handleSubmit: (values: DialectConfig) => Promise<void>;
  isNew?: boolean;
};

export function DatabaseForm({
  form,
  handleSubmit,
  isNew = true,
}: DatabaseFormProps) {
  const watchDialect = form.watch('dialect');

  return (
    <Form {...form}>
      <form
        onSubmit={form.handleSubmit(handleSubmit)}
        className="flex flex-col"
      >
        <div className="flex-1 space-y-4">
          <FormField
            control={form.control}
            name="dialect"
            render={({ field }) => (
              <FormItem className="flex items-center w-full">
                <FormLabel className="w-1/11 mt-2">Dialect</FormLabel>
                <Select
                  onValueChange={field.onChange}
                  defaultValue={field.value}
                  disabled={!isNew}
                  {...field}
                >
                  <FormControl className="flex-grow">
                    <SelectTrigger>
                      <SelectValue placeholder="Select a dialect" />
                    </SelectTrigger>
                  </FormControl>
                  <SelectContent>
                    <SelectItem value="duckdb">DuckDB</SelectItem>
                    <SelectItem value="folder">Data Folder</SelectItem>
                  </SelectContent>
                </Select>
              </FormItem>
            )}
          />
          {watchDialect == 'duckdb' ||
          watchDialect == 'folder' ? (
            <>
              <FormField
                control={form.control}
                name="path"
                render={({ field }) => (
                  <FormItem className="flex items-center w-full">
                    <FormLabel className="w-1/10 mt-2">Path</FormLabel>
                    <FormControl className="flex-grow">
                      <div className="flex w-full items-center gap-1">
                        <Input {...field} className="w-full" />
                        <Button
                          variant="outline"
                          onClick={async (e) => {
                            e.preventDefault();
                            const file = await dialog.open({
                              multiple: false,
                              directory:
                                watchDialect == 'folder',
                            });
                            if (file) {
                              form.setValue('path', file);
                            }
                          }}
                        >
                          Select
                        </Button>
                      </div>
                    </FormControl>
                  </FormItem>
                )}
              />
            </>
          ) : null}
          {watchDialect == 'duckdb' ? (
            <>
              <FormField
                control={form.control}
                name="cwd"
                render={({ field }) => (
                  <FormItem className="flex items-center w-full">
                    <FormLabel className="w-1/10 mt-2">Work Path</FormLabel>
                    <FormControl className="flex-grow">
                      <Input {...field} className="w-full" />
                    </FormControl>
                    <FormMessage />
                  </FormItem>
                )}
              />
            </>
          ) : null}
        </div>
      </form>
    </Form>
  );
}

export function DatabaseDialog() {
  const appendDB = useDBListStore((state) => state.append);
  const updateDB = useDBListStore((state) => state.updateByConfig);

  async function handleAddData() {
    const file = await dialog.open({
      multiple: false,
      filters: [
        { name: 'DuckDB', extensions: ['duckdb', 'db'] },
      ],
    });
    if (!file) return;

    const config = { path: file as string, dialect: 'duckdb' as const };
    const initData = {
      id: nanoid(),
      dialect: 'duckdb' as const,
      config,
      displayName: (file as string).split(/[\\/]/).pop() ?? file as string,
      data: {} as TreeNode,
      loading: true,
    };
    appendDB(initData);
    updateDB(initData.id, config);
  }

  return (
    <TooltipButton tooltip="Add duckdb" icon={<IconDatabasePlus />} onClick={handleAddData} />
  );
}
