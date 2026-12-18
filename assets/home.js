// Home: upload documents, keep signatures.

import { hydrate, openPad } from './ink.js';

hydrate();
for (const time of document.querySelectorAll('time')) {
  time.textContent = new Date(time.dateTime * 1000).toLocaleDateString(undefined, { dateStyle: 'medium' });
}

// ─── Upload: the request body is the file itself ────────────────────────────

const drop = document.querySelector('#drop');
const [headline, note] = drop.querySelectorAll('strong, span');

async function upload(file) {
  if (!file) return;
  drop.classList.add('busy');
  [headline.textContent, note.textContent] = [`Uploading ${file.name}…`, ''];
  const reply = await fetch(`/documents?name=${encodeURIComponent(file.name)}`, { method: 'POST', body: file }).catch(() => null);
  if (reply?.ok) return location.assign(await reply.text());
  drop.classList.remove('busy');
  headline.textContent = reply ? await reply.text() : 'The upload did not go through.';
  note.textContent = 'Drop another PDF, or click to choose one';
}

drop.querySelector('input').addEventListener('change', event => upload(event.target.files[0]));

// The whole window is the drop target; the dashed box just says so.
addEventListener('dragover', event => {
  event.preventDefault();
  drop.classList.add('over');
});
addEventListener('dragleave', event => event.relatedTarget || drop.classList.remove('over'));
addEventListener('drop', event => {
  event.preventDefault();
  drop.classList.remove('over');
  upload(event.dataTransfer.files[0]);
});

// ─── Signatures ─────────────────────────────────────────────────────────────

document.querySelector('#new-signature').addEventListener('click', async () => {
  const made = await openPad({ title: 'New signature', label: 'Label', placeholder: 'Full signature, initials…', name: 'My signature' });
  if (!made) return;
  await fetch(`/signatures?name=${encodeURIComponent(made.name)}`, { method: 'POST', body: made.ink });
  location.reload();
});
