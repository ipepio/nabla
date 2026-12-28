import { t } from '@/lib/i18n';

// Translate the label, not the value sent to the host. A provider can add levels.
const levels = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const;
export function effortLabel(value: string) {
  const known = levels.find(level => level === value);
  return known ? t(`mobile.effort.${known}`) : value;
}
