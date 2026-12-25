<?php
// What your website does for a logged-in student: makes a code that works once, for 10 minutes.
declare(strict_types=1);
if (PHP_SAPI !== 'cli' || $argc !== 2) {
    exit("Usage: php make-code.php S-001\n");
}
require __DIR__ . '/db.php';

$db = open_school();
$known = $db->prepare('select 1 from students where id = ?');
$known->execute([$argv[1]]);
if (!$known->fetch()) {
    exit("No such student.\n");
}
$code = strtoupper(bin2hex(random_bytes(4)));
$db->prepare('insert into codes values (?, ?, ?)')->execute([code_hash($code), $argv[1], time() + 600]);
echo "Send this to the bot: link $code\n";
