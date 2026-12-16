import { describe, expect, it } from 'vitest';
import { completeClockTime, formatClockTime, maskClockTime, parseClockTime } from './time-input';

describe('24-hour clock input', () => {
  it('inserts the colon while typing', () => {
    expect(maskClockTime('2')).toBe('2');
    expect(maskClockTime('23')).toBe('23');
    expect(maskClockTime('230')).toBe('23:0');
    expect(maskClockTime('2300')).toBe('23:00');
    expect(maskClockTime('23:00')).toBe('23:00');
  });

  it('clamps hours and minutes to real clock values', () => {
    expect(maskClockTime('29:00')).toBe('23:00');
    expect(maskClockTime('99')).toBe('23');
    expect(maskClockTime('12:99')).toBe('12:59');
    expect(maskClockTime('9')).toBe('09');
  });

  it('treats a single digit above the tens limit as a leading zero', () => {
    expect(maskClockTime('9')).toBe('09');
    expect(maskClockTime('12:7')).toBe('12:07');
  });

  it('accepts pasted values with a single-digit hour', () => {
    expect(maskClockTime('9:30')).toBe('09:30');
    expect(maskClockTime('8:05')).toBe('08:05');
  });

  it('completes partial values on blur', () => {
    expect(completeClockTime('9')).toBe('09:00');
    expect(completeClockTime('09:5')).toBe('09:50');
    expect(completeClockTime('23')).toBe('23:00');
    expect(completeClockTime('')).toBe('');
  });

  it('formats minutes since midnight', () => {
    expect(formatClockTime(22 * 60)).toBe('22:00');
    expect(formatClockTime(9 * 60 + 5)).toBe('09:05');
  });

  it('rejects incomplete or out-of-range values', () => {
    expect(parseClockTime('23:00')).toBe(23 * 60);
    expect(parseClockTime('23')).toBeNull();
    expect(parseClockTime('29:00')).toBeNull();
    expect(parseClockTime('23:60')).toBeNull();
  });
});
