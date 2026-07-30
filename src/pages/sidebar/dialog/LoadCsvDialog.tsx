import { IconFileTypeCsv } from '@tabler/icons-react';
import { invoke } from '@tauri-apps/api/core';
import * as dialog from '@tauri-apps/plugin-dialog';
import { useState } from 'react';
import { useForm } from 'react-hook-form';

import { getDB } from '@/api';
import { Dialog } from '@/components/custom/Dialog';
import { TooltipButton } from '@/components/custom/button';
import { Button } from '@/components/ui/button';
import { DialogFooter } from '@/components/ui/dialog';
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
import { DuckdbConfig, useDBListStore } from '@/stores/dbList';
import { toast } from '@/lib/toast';

export function LoadCsvDialog() {
  const [open, setOpen] = useState(false);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const appendDB = useDBListStore((state) => state.append);

  const form = useForm({
    defaultValues: {
      path: '',
      quote: '"',
      tableName: 't1',
      allVarchar: 'true',
      chunkSize: '10000000',
    },
  });

  async function onSubmit(values: {
    path: string;
    quote: string;
    tableName: string;
    allVarchar: string;
    chunkSize: string;
  }) {
    const {
      path,
      quote,
      tableName,
      allVarchar,
      chunkSize: chunkSizeStr,
    } = values;

    if (!path) {
      toast.error('"Csv path" cannot be empty');
      return false;
    }
    if (!tableName) {
      toast.error('"Table name" cannot be empty');
      return false;
    }

    try {
      const chunkSize =
        chunkSizeStr && Number.isFinite(Number(chunkSizeStr))
          ? Number(chunkSizeStr)
          : 10_000_000;
      const result = await invoke('load_csv', {
        path,
        quote,
        tableName,
        allVarchar,
        chunkSize,
      });

      const duckdbConfig: DuckdbConfig = {
        path: path.replace(/\.[^/.]+$/, '.duckdb'),
        dialect: 'duckdb',
      };
      const data = await getDB(duckdbConfig);
      appendDB(data);
      setOpen(false);
      toast.success(`Load CSV successfully, elapsed time ${result} s`);
      return true;
    } catch (e) {
      toast.error(`${e}`);
      return false;
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={setOpen}
      title="Load csv into duckdb"
      className="min-w-[800px] min-h-[500px]"
      trigger={<TooltipButton tooltip="Load CSV" icon={<IconFileTypeCsv />} />}
    >
      <Form {...form}>
        <form onSubmit={form.handleSubmit(onSubmit)} className="flex flex-col">
          <div className="flex-1 space-y-4">
            <FormField
              control={form.control}
              name="path"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-1/8 mt-2">Csv path</FormLabel>
                  <FormControl className="flex-grow">
                    <div className="flex w-full items-center gap-1">
                      <Input {...field} className="w-full" />
                      <Button
                        variant="outline"
                        onClick={async (e) => {
                          e.preventDefault();
                          const file = await dialog.open({
                            multiple: false,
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
            <FormField
              control={form.control}
              name="quote"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-1/8 mt-2">Quote</FormLabel>
                  <FormControl className="flex-grow">
                    <Input {...field} className="w-full" />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="tableName"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-1/8 mt-2">Table name</FormLabel>
                  <FormControl className="flex-grow">
                    <Input {...field} className="w-full" />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="allVarchar"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-1/8 mt-2">All Varchar</FormLabel>
                  <FormControl className="flex-grow">
                    <Select
                      onValueChange={field.onChange}
                      defaultValue={field.value || 'true'}
                    >
                      <SelectTrigger className="w-full">
                        <SelectValue placeholder="Select a value" />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="true">True</SelectItem>
                        <SelectItem value="false">False</SelectItem>
                      </SelectContent>
                    </Select>
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="chunkSize"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-1/8 mt-2">Chunk Size</FormLabel>
                  <FormControl className="flex-grow">
                    <Input
                      {...field}
                      type="number"
                      placeholder="Empty for no splitting"
                      min="0"
                      className="w-full"
                    />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
          </div>
        </form>
      </Form>
      <DialogFooter>
        <Button
          type="button"
          variant="secondary"
          onClick={() => setOpen(false)}
        >
          Cancel
        </Button>
        <Button
          type="submit"
          onClick={async (e) => {
            e.preventDefault();
            setIsSubmitting(true);
            const success = await onSubmit(form.getValues());
            if (success) setOpen(false);
            setIsSubmitting(false);
          }}
          disabled={isSubmitting}
        >
          {isSubmitting ? 'Loading...' : 'Ok'}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
