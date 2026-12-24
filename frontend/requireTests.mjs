// Reporter for `npm test`: the normal spec output, plus a failure when no test ran.
// Node exits 0 when the pattern matches no file, so a broken pattern would look green.
import { Readable } from 'node:stream';
import { spec } from 'node:test/reporters';

async function* failWithoutTests(events) {
  let tests = 0;
  for await (const event of events) {
    // The summary without a file is the one for the whole run.
    if (event.type === 'test:summary' && event.data.file === undefined) {
      tests = event.data.counts.tests;
    }
    yield event;
  }
  if (tests === 0) {
    console.error('No tests ran: check the file pattern of the "test" script in package.json.');
    process.exitCode = 1;
  }
}

export default async function* requireTests(events) {
  yield* Readable.from(failWithoutTests(events)).pipe(new spec());
}
