import { DownloadIcon } from 'lucide-react';
import { useState } from 'react';
import { useForm } from 'react-hook-form';

import { exportCsv } from '@/api';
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
import { toast } from '@/lib/toast';

interface ExportFileDialogProps {
  dbId: string;
  sql: string;
}

type ExportFormValues = {
  filePath: string;
  format: 'csv' | 'parquet' | 'xlsx';
  separator: string;
  sql: string;
};

export function ExportFileDialog({ dbId, sql }: ExportFileDialogProps) {
  const [open, setOpen] = useState(false);
  const [isSubmitting, setIsSubmitting] = useState(false);

  const form = useForm<ExportFormValues>({
    defaultValues: {
      filePath: '',
      format: 'csv',
      separator: '|',
      sql: '',
    },
  });

  const watchFormat = form.watch('format');

  async function onSubmit(values: ExportFormValues) {
    if (!values.filePath) {
      toast.error('"File path" cannot be empty');
      return false;
    }

    const finalSql = values.sql.trim() || sql;

    const info = toast.loading('Exporting file...');
    try {
      const sep = values.separator === '\\t' ? '\t' : values.separator;
      await exportCsv({
        file: values.filePath,
        dbId,
        sql: finalSql,
        format: values.format,
        separator: values.format === 'csv' ? sep : undefined,
        limit: 0,
        offset: 0,
      });
      toast.dismiss(info);
      toast.success(`Exported as ${values.format} file`);
      return true;
    } catch (e) {
      toast.dismiss(info);
      toast.error(`${e}`);
      return false;
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={setOpen}
      title="Export Data"
      className="min-w-[600px]"
      trigger={<TooltipButton icon={<DownloadIcon />} tooltip="Export" />}
    >
      <Form {...form}>
        <form onSubmit={form.handleSubmit(onSubmit)} className="flex flex-col">
          <div className="flex-1 space-y-4">
            <FormField
              control={form.control}
              name="filePath"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-20 mt-2">File Path</FormLabel>
                  <FormControl className="flex-grow">
                    <Input
                      {...field}
                      placeholder="e.g. /home/user/export.csv"
                      className="w-full min-w-[400px]"
                    />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="sql"
              render={({ field }) => (
                <FormItem className="flex items-start w-full">
                  <FormLabel className="w-20 mt-2">SQL</FormLabel>
                  <FormControl className="flex-grow">
                    <textarea
                      {...field}
                      rows={8}
                      placeholder={`${sql.replace('select * from (', '').replace(') ____ limit 500 offset 0', '')}`}
                      className="w-full min-w-[400px] rounded-md border border-input bg-background px-3 py-2 text-sm ring-offset-background placeholder:text-muted-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 font-mono resize-y"
                    />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            <FormField
              control={form.control}
              name="format"
              render={({ field }) => (
                <FormItem className="flex items-center w-full">
                  <FormLabel className="w-20 mt-2">Format</FormLabel>
                  <FormControl className="flex-grow">
                    <Select
                      onValueChange={field.onChange}
                      defaultValue={field.value}
                    >
                      <SelectTrigger className="w-full">
                        <SelectValue placeholder="Select format" />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="csv">CSV</SelectItem>
                        <SelectItem value="parquet">Parquet</SelectItem>
                        <SelectItem value="xlsx">XLSX</SelectItem>
                      </SelectContent>
                    </Select>
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
            {watchFormat === 'csv' && (
              <FormField
                control={form.control}
                name="separator"
                render={({ field }) => (
                  <FormItem className="flex items-center w-full">
                    <FormLabel className="w-20 mt-2">Separator</FormLabel>
                    <FormControl className="flex-grow">
                      <Select
                        onValueChange={field.onChange}
                        defaultValue={field.value}
                      >
                        <SelectTrigger className="w-full">
                          <SelectValue placeholder="Select separator" />
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value=",">, (comma)</SelectItem>
                          <SelectItem value="|">| (pipe)</SelectItem>
                          <SelectItem value=";">; (semicolon)</SelectItem>
                          <SelectItem value="^">^ (caret)</SelectItem>
                          <SelectItem value="\t">\t (tab)</SelectItem>
                        </SelectContent>
                      </Select>
                    </FormControl>
                    <FormMessage />
                  </FormItem>
                )}
              />
            )}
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
          {isSubmitting ? 'Exporting...' : 'Export'}
        </Button>
      </DialogFooter>
    </Dialog>
  );
}
