import { state } from 'eggmail-ui';

const dayOf = (time: Date) => time.toDateString();
const day = state(dayOf(new Date()));

export const today = () => day();

export function lookAtTheClock(): void {
  day.set(dayOf(new Date()));
}
