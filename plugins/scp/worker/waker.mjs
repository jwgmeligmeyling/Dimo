// dimo x wraps worker replies in a success envelope. SCP needs bare JSON and exit 77 for a decline.
import { spawnSync } from 'node:child_process';

const cli = spawnSync('dimo', ['x', 'scp', 'wake', '--payload', '-', '--json'], {
  stdio: ['inherit', 'pipe', 'inherit'],
  encoding: 'utf8',
  timeout: 50000,
});
if (cli.status !== 0) {
  console.error('SCP wake failed. Check the Dimo CLI and host connection.');
  process.exitCode = 1;
} else {
  const result = JSON.parse(cli.stdout).data.result;
  if (result.declined === 'gone' || result.declined === 'policy') {
    console.log(JSON.stringify({ declined: result.declined }));
    process.exitCode = 77;
  } else if (result.resuming !== true) {
    throw new Error('Unexpected Dimo wake response');
  }
}
