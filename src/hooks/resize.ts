import { debounce } from 'radash';
import { useMemo, useState } from 'react';
import useResizeObserver, { ObservedSize } from 'use-resize-observer';

export const useDebouncedResizeObserver = (delay: number) => {
  const [size, setSize] = useState({} as ObservedSize);
  const onResize = useMemo(() => debounce({ delay }, setSize), [delay]);
  const { ref } = useResizeObserver({ onResize });

  return { ref, ...size };
};
