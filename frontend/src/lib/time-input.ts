// Helpers for a 24-hour "HH:MM" text input. A native time input renders as
// AM/PM whenever the browser locale uses a 12-hour clock, so these fields are
// plain text inputs that keep every keystroke on a real clock value.

/** Minutes since midnight, or `null` when the value is not a complete "HH:MM". */
export function parseClockTime(value: string): number | null {
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(value)) return null;
  const [hours, minutes] = value.split(':').map(Number);
  return hours * 60 + minutes;
}

function clampPart(part: string, max: number): string {
  if (part.length === 0) return '';
  const value = Number(part);
  if (part.length === 1) return value > Math.floor(max / 10) ? `0${part}` : part;
  return String(Math.min(value, max)).padStart(2, '0');
}

/**
 * Masks raw input into a clock value while typing. Hours are clamped to 0-23
 * and minutes to 0-59, so impossible values such as "29:00" can never be
 * entered. The colon is inserted automatically.
 */
export function maskClockTime(value: string): string {
  if (value.includes(':')) {
    const [rawHours, ...rawMinutes] = value.split(':');
    const hoursDigits = rawHours.replace(/\D/g, '').slice(0, 2);
    const minuteDigits = rawMinutes.join('').replace(/\D/g, '').slice(0, 2);
    if (!hoursDigits && !minuteDigits) return '';
    const hours = clampPart(hoursDigits, 23).padStart(2, '0');
    if (!minuteDigits) return `${hours}:`;
    return `${hours}:${clampPart(minuteDigits, 59)}`;
  }
  const digits = value.replace(/\D/g, '').slice(0, 4);
  const hours = clampPart(digits.slice(0, 2), 23);
  if (digits.length <= 2) return hours;
  return `${hours.padStart(2, '0')}:${clampPart(digits.slice(2), 59)}`;
}

/** Formats minutes since midnight as a 24-hour "HH:MM" value. */
export function formatClockTime(value: number): string {
  return `${String(Math.floor(value / 60)).padStart(2, '0')}:${String(value % 60).padStart(2, '0')}`;
}

/**
 * Completes a partial value ("9" or "09:5") to "HH:MM" when the field loses
 * focus, so the user never has to type the colon or leading zeros.
 */
export function completeClockTime(value: string): string {
  const digits = value.replace(/\D/g, '').slice(0, 4);
  if (digits.length === 0) return value;
  const [hours, minutes = ''] = maskClockTime(digits).split(':');
  return `${hours.padStart(2, '0')}:${minutes.padEnd(2, '0')}`;
}
