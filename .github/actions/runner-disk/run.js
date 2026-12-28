// A composite action has no step that runs when the job ends; a JavaScript action does.
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const stage = process.env.STATE_started ? 'end' : 'start';
if (stage === 'start') fs.appendFileSync(process.env.GITHUB_STATE, 'started=1\n');
execFileSync('bash', [path.join(__dirname, 'disk.sh'), stage], { stdio: 'inherit' });
