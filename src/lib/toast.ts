import { toast as sonnerToast } from 'sonner';

import { atomStore } from '@/stores';
import { addNotificationAtom } from '@/stores/notifications';

const store = atomStore;

type ToastType = 'success' | 'error' | 'info' | 'warning';

function notify(type: ToastType, message: string) {
  store.set(addNotificationAtom, { type, message });
}

export const toast = {
  success(message: string) {
    notify('success', message);
    return sonnerToast.success(message);
  },
  error(message: string) {
    notify('error', message);
    return sonnerToast.error(message);
  },
  info(message: string) {
    notify('info', message);
    return sonnerToast.info(message);
  },
  warning(message: string) {
    notify('warning', message);
    return sonnerToast.warning(message);
  },
  message(message: string) {
    notify('info', message);
    return sonnerToast.message(message);
  },
  loading(message: string) {
    return sonnerToast.loading(message);
  },
  dismiss(toastId?: string | number) {
    sonnerToast.dismiss(toastId);
  },
};
