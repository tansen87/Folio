// @ts-ignore
import * as EditorWorker from 'monaco-editor/esm/vs/editor/editor.worker.js';
import { ICreateData } from 'monaco-sql-languages/esm/baseSQLWorker';
import { worker } from 'monaco-sql-languages/esm/fillers/monaco-editor-core';

import { DuckDBWorker } from '@/sql/duckdb/duckdbWorker';

self.onmessage = () => {
  // ignore the first message
  EditorWorker.initialize(
    (ctx: worker.IWorkerContext, createData: ICreateData) => {
      return new DuckDBWorker(ctx, createData);
    },
  );
};
