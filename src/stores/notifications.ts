import { atom } from 'jotai';

export type Notification = {
  id: string;
  type: 'success' | 'error' | 'info' | 'warning';
  message: string;
  timestamp: number;
};

const MAX_NOTIFICATIONS = 100;

export const notificationsAtom = atom<Notification[]>([]);

export const addNotificationAtom = atom(
  null,
  (get, set, update: Omit<Notification, 'id' | 'timestamp'>) => {
    const prev = get(notificationsAtom);
    const next: Notification[] = [
      {
        ...update,
        id: crypto.randomUUID(),
        timestamp: Date.now(),
      },
      ...prev,
    ].slice(0, MAX_NOTIFICATIONS);
    set(notificationsAtom, next);
  },
);

export const clearNotificationsAtom = atom(null, (_get, set) => {
  set(notificationsAtom, []);
});
