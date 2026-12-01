import { describe, expect, it } from 'vitest';
import type { Backend } from '../api/types';
import { describeBackend, MAX_GOVEE_ADDRESSES, parseAddresses } from './format';

describe('parseAddresses', () => {
  it('reads addresses split by spaces, commas, semicolons and new lines', () => {
    expect(parseAddresses('192.168.1.23, 192.168.1.24;10.0.0.5\n 172.16.0.1')).toEqual({
      addresses: ['192.168.1.23', '192.168.1.24', '10.0.0.5', '172.16.0.1'],
      bad: null,
    });
  });

  it('accepts an empty box and ignores repeats', () => {
    expect(parseAddresses('')).toEqual({ addresses: [], bad: null });
    expect(parseAddresses('  , ,')).toEqual({ addresses: [], bad: null });
    expect(parseAddresses('1.2.3.4 1.2.3.4').addresses).toEqual(['1.2.3.4']);
  });

  it('names the first thing that is not an IPv4 address', () => {
    for (const bad of ['govee', '192.168.1', '192.168.1.256', '1.2.3.4.5', '192.168.1.-1', 'fe80::1', '192.168.01.1x', '１.2.3.4']) {
      expect(parseAddresses(`10.0.0.1 ${bad} 10.0.0.2`).bad, bad).toBe(bad);
    }
  });

  it('accepts the edges of the range', () => {
    expect(parseAddresses('0.0.0.0 255.255.255.255 1.10.100.199').bad).toBeNull();
  });

  it('refuses more than the daemon accepts', () => {
    const many = Array.from({ length: MAX_GOVEE_ADDRESSES + 1 }, (_, i) => `10.0.${Math.floor(i / 200)}.${i % 200}`).join(' ');
    expect(parseAddresses(many).bad).toMatch(/more than 32/);
    expect(parseAddresses(many.split(' ').slice(0, MAX_GOVEE_ADDRESSES).join(' ')).bad).toBeNull();
  });
});

describe('describeBackend for Govee', () => {
  const base: Backend = { id: 'govee', kind: 'govee', state: 'connected', message: '2 Govee lights', devices: 2, address: null };

  it('shows the daemon message when connected', () => {
    expect(describeBackend(base)).toEqual({ headline: 'Connected', hint: '2 Govee lights', tone: 'ok' });
  });

  it('reports a taken port as the headline, without the retry countdown', () => {
    const note = describeBackend({
      ...base,
      state: 'error',
      devices: 0,
      message: 'cannot listen on UDP port 4002: address in use. Another program may be using it; retrying in 10s',
    });
    expect(note.tone).toBe('fault');
    expect(note.headline).toMatch(/cannot listen on UDP port 4002/);
    expect(note.headline).not.toMatch(/retrying/);
  });
});
