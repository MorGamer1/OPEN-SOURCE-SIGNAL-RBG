import { describe, expect, it } from 'vitest';
import type { LayerState } from '../api/types';
import { describeTargets, percent, pickLayer, stepPosition, targetChoices, toggleTarget } from './layers';

const effect = { id: 'solid', name: 'Solid', description: '', specs: [], values: {} };
const layer = (id: number): LayerState => ({ id, name: `L${id}`, enabled: true, blend: 'normal', opacity: 1, targets: [], effect });
const device = (id: string, name: string, controller?: { id: string; name: string }) => ({
  id,
  name,
  controller: controller ? { id: controller.id, name: controller.name, leds: 10, zones: [] } : null,
});

describe('targetChoices', () => {
  it('lists each device, and a split device as a whole first and then its parts', () => {
    const board = { id: 'pc:board', name: 'MSI board' };
    const choices = targetChoices([
      device('pc:board~fan', 'MSI board / Fan', board),
      device('pc:board~strip', 'MSI board / Strip', board),
      device('pc:keys', 'Keyboard', { id: 'pc:keys', name: 'Keyboard' }),
      device('sim:one', 'Virtual'),
    ]);
    expect(choices).toEqual([
      { id: 'pc:board', label: 'MSI board (all parts)' },
      { id: 'pc:board~fan', label: 'MSI board / Fan' },
      { id: 'pc:board~strip', label: 'MSI board / Strip' },
      { id: 'pc:keys', label: 'Keyboard' },
      { id: 'sim:one', label: 'Virtual' },
    ]);
  });
});

describe('describeTargets', () => {
  const choices = [
    { id: 'a', label: 'Fans' },
    { id: 'b', label: 'Strip' },
    { id: 'c', label: 'Keyboard' },
  ];
  it('says "All devices" for none, and names the ones chosen', () => {
    expect(describeTargets([], choices)).toBe('All devices');
    expect(describeTargets(['a'], choices)).toBe('Fans');
    expect(describeTargets(['a', 'b'], choices)).toBe('Fans, Strip');
    expect(describeTargets(['a', 'b', 'c'], choices)).toBe('Fans, Strip and 1 more');
  });
  it('shows the id of a device that is not there (unplugged)', () => {
    expect(describeTargets(['gone:device'], choices)).toBe('gone:device');
  });
});

describe('toggleTarget', () => {
  it('adds and removes without touching the original', () => {
    const before = ['a'];
    expect(toggleTarget(before, 'b')).toEqual(['a', 'b']);
    expect(toggleTarget(['a', 'b'], 'a')).toEqual(['b']);
    expect(before).toEqual(['a']);
  });
});

describe('pickLayer and stepPosition', () => {
  const layers = [layer(1), layer(5), layer(9)];
  it('picks the chosen layer, or the bottom one when it is gone', () => {
    expect(pickLayer(layers, 5)?.id).toBe(5);
    expect(pickLayer(layers, 77)?.id).toBe(1);
    expect(pickLayer(layers, null)?.id).toBe(1);
    expect(pickLayer([], null)).toBeUndefined();
  });
  it('moves one step towards the top (the end of the list) or the bottom', () => {
    expect(stepPosition(layers, 5, 'up')).toBe(2);
    expect(stepPosition(layers, 5, 'down')).toBe(0);
    expect(stepPosition(layers, 9, 'up')).toBeNull();
    expect(stepPosition(layers, 1, 'down')).toBeNull();
    expect(stepPosition(layers, 42, 'up')).toBeNull();
  });
});

describe('percent', () => {
  it('rounds and stays within 0 to 100', () => {
    expect([percent(0.5), percent(0.004), percent(2), percent(-1)]).toEqual([50, 0, 100, 0]);
  });
});
