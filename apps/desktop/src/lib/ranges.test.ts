import { describe, expect, test } from 'bun:test';
import {
  formatTimestamp,
  nextRangeId,
  parseTimestamp,
  randomRangeColor,
  rangeColorContrast,
  validateRanges,
} from './ranges';

describe('timestamp parsing', () => {
  test('parses whole-second times with hours above 23', () => {
    expect(parseTimestamp('01:00:00')).toBe(3_600_000_000);
    expect(parseTimestamp('04:00:00')).toBe(14_400_000_000);
    expect(parseTimestamp('10:20:30')).toBe((10 * 3600 + 20 * 60 + 30) * 1_000_000);
  });

  test('rejects invalid fields and fractional seconds', () => {
    expect(parseTimestamp('1:2')).toBeNull();
    expect(parseTimestamp('00:60:00')).toBeNull();
    expect(parseTimestamp('00:00:60')).toBeNull();
    expect(parseTimestamp('-1:00:00')).toBeNull();
    expect(parseTimestamp('00:00:01.5')).toBeNull();
    expect(parseTimestamp('00:00:01.000001')).toBeNull();
    expect(parseTimestamp('00:00:01.1234567')).toBeNull();
  });

  test('formats whole seconds back to the same values', () => {
    expect(formatTimestamp(3_600_000_000)).toBe('01:00:00');
    expect(formatTimestamp(14_400_000_000)).toBe('04:00:00');
    expect(formatTimestamp(1_999_999)).toBe('00:00:01');
    expect(formatTimestamp(0)).toBe('00:00:00');
  });
});

describe('range validation', () => {
  test('accepts the four-hour example and sums nominal duration', () => {
    const result = validateRanges(
      [
        { id: 'A', start: '01:00:00', end: '02:00:00' },
        { id: 'B', start: '02:30:00', end: '03:00:00' },
      ],
      14_400_000_000,
    );
    expect(result.errors).toEqual([]);
    expect(result.overlaps).toEqual([]);
    expect(result.validRanges).toHaveLength(2);
    expect(result.nominalUs).toBe(5_400_000_000);
  });

  test('reports reversed, zero-length, duplicate and out-of-bounds ranges', () => {
    const result = validateRanges(
      [
        { id: 'A', start: '02:00:00', end: '01:00:00' },
        { id: 'A', start: '00:00:00', end: '00:00:00' },
        { id: 'C', start: '03:30:00', end: '04:00:01' },
      ],
      14_400_000_000,
    );
    expect(result.errors.some((e) => e.includes('end must be after start'))).toBe(true);
    expect(result.errors.some((e) => e.includes('duplicate label'))).toBe(true);
    expect(result.errors.some((e) => e.includes('past the source duration'))).toBe(true);
    expect(result.validRanges).toHaveLength(0);
    expect(result.nominalUs).toBeNull();
  });

  test('rejects fractional time input and asks for whole seconds', () => {
    const result = validateRanges([{ id: 'A', start: '01:00:00.5', end: '02:00:00' }]);
    expect(result.errors).toContain('Range A: start time must be HH:MM:SS.');
    expect(result.validRanges).toHaveLength(0);
  });

  test('detects overlaps but still returns valid ranges in order', () => {
    const result = validateRanges([
      { id: 'A', start: '01:00:00', end: '02:00:00' },
      { id: 'B', start: '01:30:00', end: '02:30:00' },
    ]);
    expect(result.overlaps).toEqual([[0, 1]]);
    expect(result.validRanges.map((r) => r.id)).toEqual(['A', 'B']);
    expect(result.nominalUs).toBe(7_200_000_000);
  });

  test('assigns visible random hex colors that stay distinct', () => {
    const seen: string[] = [];
    for (let i = 0; i < 10; i++) {
      const color = randomRangeColor(seen);
      expect(color).toMatch(/^#[0-9A-F]{6}$/);
      expect(rangeColorContrast(color)).toBeGreaterThanOrEqual(4.5);
      expect(seen).not.toContain(color);
      seen.push(color);
    }
  });

  test('assigns the next free label', () => {
    expect(nextRangeId([])).toBe('A');
    expect(nextRangeId([{ id: 'A', start: '', end: '' }])).toBe('B');
    expect(nextRangeId([{ id: 'A', start: '', end: '' }, { id: 'B', start: '', end: '' }])).toBe('C');
  });
});
