import { action, derived, loaded } from 'eggmail-ui';
import { useText } from '../../i18n';
import { problemText } from '../../lib/errors';
import { notificationState, turnOffNotifications, turnOnNotifications } from '../../lib/notifications';
import { SettingSwitch } from './GeneralSettings';

export function NotificationSwitch() {
  const texts = useText();
  const { notifications } = texts;
  const known = loaded(notificationState);
  const change = action(async (isOn: boolean) => {
    known.setData(await (isOn ? turnOnNotifications() : turnOffNotifications()));
  });
  const isPossible = derived(() => known.data() === 'on' || known.data() === 'off');
  const hint = () => {
    if (change.error() !== undefined) return problemText(change.error(), texts);
    if (known.data() === 'refused') return notifications.refused;
    return known.data() === 'unsupported' ? notifications.unsupported : notifications.hint;
  };
  return () => (
    <SettingSwitch
      label={notifications.here}
      hint={hint()}
      isOn={() => known.data() === 'on'}
      isDisabled={() => !isPossible() || change.isBusy()}
      onChange={(isOn) => void change.run(isOn)}
    />
  );
}
