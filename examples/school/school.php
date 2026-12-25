<?php
// Links a ChizChat user to an account in your own system, then shows private data.
//
// "verified" means it is the same person as before, not which student they are. So your website,
// where they are logged in, shows a one-time code, and sending it to the bot links the two.
// Run "php make-code.php S-001" to play the part of the website.
declare(strict_types=1);
require __DIR__ . '/db.php';

$request = json_decode(stream_get_contents(STDIN), true, flags: JSON_THROW_ON_ERROR);
$user = $request['user']['id'];
$db = open_school();

function linked(PDO $db, string $user): ?array
{
    $find = $db->prepare('select s.* from links l join students s on s.id = l.student where l.user_id = ?');
    $find->execute([$user]);
    return $find->fetch() ?: null;
}

function link_account(PDO $db, string $user, string $code): string
{
    // Someone could try codes until one fits, so each user gets 5 tries an hour.
    $db->prepare('delete from tries where at < ?')->execute([time() - 3600]);
    $db->prepare('insert into tries values (?, ?)')->execute([$user, time()]);
    $count = $db->prepare('select count(*) from tries where user_id = ?');
    $count->execute([$user]);
    if ($count->fetchColumn() > 5) {
        return 'Too many tries. Please wait an hour.';
    }
    // Deleting and reading in one step means that a code works once, even if sent twice at once.
    $take = $db->prepare('delete from codes where hash = ? and expires > ? returning student');
    $take->execute([code_hash($code), time()]);
    $student = $take->fetchAll()[0]['student'] ?? null;
    if ($student === null) {
        return 'That code is wrong or too old. Please get a new one from the student portal.';
    }
    $db->prepare('insert or replace into links values (?, ?)')->execute([$user, $student]);
    return 'Your account is connected. Send "tuition" to see your balance.';
}

echo match ($request['command']) {
    'link' => link_account($db, $user, $request['args']),
    'unlink' => (function () use ($db, $user) {
        $db->prepare('delete from links where user_id = ?')->execute([$user]);
        return 'Your account is disconnected.';
    })(),
    default => ($student = linked($db, $user))
        ? sprintf('%s: ₱%s to pay, due %s.', $student['name'], number_format((float) $student['owed'], 2), $student['due'])
        : 'Please connect your account first. Get a code from the student portal, then send "link" and the code.',
};
