// Bookings, with one row per time in a small database. Needs Node.js 22.13 or newer.
//
// Two people can ask for the same time in the same second, and the bot runs a copy of this
// program for each. The database decides: a time can be booked once, and a person has one booking.
import { readFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';

const HOURS = [9, 10, 11, 14, 15, 16];
const SHOWN = 6;

const { command, args, user } = JSON.parse(readFileSync(0, 'utf8'));
const db = new DatabaseSync('clinic.db');
db.exec(`pragma busy_timeout = 5000;
  create table if not exists bookings (slot text primary key, user_id text not null unique, name text not null)`);

const two = (n) => String(n).padStart(2, '0');
/** The next two weeks, Monday to Friday. A code such as 0105-09 is January 5, 9:00. */
function upcoming() {
  const slots = [];
  const now = new Date();
  for (let day = 0; day < 14; day++) {
    for (const hour of HOURS) {
      const at = new Date(now.getFullYear(), now.getMonth(), now.getDate() + day, hour);
      if (at <= now || at.getDay() === 0 || at.getDay() === 6) continue;
      slots.push({
        id: `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(hour)}:00`,
        code: `${two(at.getMonth() + 1)}${two(at.getDate())}-${two(hour)}`,
        label: at.toLocaleString('en-US', { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric' }),
      });
    }
  }
  return slots;
}
const slots = upcoming();
const mine = () => {
  const row = db.prepare('select slot from bookings where user_id = ?').get(user.id);
  return row && slots.find((s) => s.id === row.slot);
};

const actions = {
  slots() {
    const taken = new Set(db.prepare('select slot from bookings').all().map((r) => r.slot));
    const free = slots.filter((s) => !taken.has(s.id)).slice(0, SHOWN);
    if (!free.length) return 'Sorry, everything is booked for the next two weeks.';
    return `Free times:\n${free.map((s) => `${s.label}: send "book ${s.code}"`).join('\n')}`;
  },
  book() {
    const slot = slots.find((s) => s.code === args.trim());
    if (!slot) return 'I don\'t know that time. Send "slots" to see the free ones.';
    const had = mine();
    if (had) return `You already have ${had.label}. Send "cancel" first to change it.`;
    // Bookings in the past would otherwise block a new one.
    db.prepare('delete from bookings where user_id = ?').run(user.id);
    const { changes } = db.prepare('insert or ignore into bookings values (?, ?, ?)').run(slot.id, user.id, user.name);
    return changes ? `Booked: ${slot.label}. See you then!` : 'Sorry, someone just took that time. Send "slots" for the others.';
  },
  mine() {
    const slot = mine();
    return slot ? `Your booking: ${slot.label}.` : 'You have no booking. Send "slots" to see free times.';
  },
  cancel() {
    const slot = mine();
    if (!slot) return 'You have no booking to cancel.';
    db.prepare('delete from bookings where user_id = ?').run(user.id);
    return `Cancelled: ${slot.label}.`;
  },
};
console.log(actions[command]());
