// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

// The warning page only names what was pressed. The browser decides what that
// does (SafeBrowsingBlockingPage::CommandReceived), so no address leaves here.

document.addEventListener('DOMContentLoaded', () => {
  // Looked up when something is pressed: it isn't there yet while the page
  // loads.
  const browser = () => window.certificateErrorPageController;
  const byId = id => document.getElementById(id);

  byId('primary').addEventListener('click', () => browser().dontProceed());
  byId('proceed').addEventListener('click', () => browser().proceed());

  for (const [id, open] of
           [['learn', () => browser().openHelpCenter()],
            ['credit', () => browser().openDiagnostic()]]) {
    const link = byId(id);
    link.addEventListener('click', event => {
      event.preventDefault();
      open();
    });
    link.addEventListener('auxclick', event => {
      if (event.button === 1) {
        event.preventDefault();
        open();
      }
    });
  }

  const button = byId('details-button');
  const details = byId('details');
  button.addEventListener('click', () => {
    // Pin the card's top first, so the button stays under the pointer.
    const top = document.querySelector('main').getBoundingClientRect().top;
    document.body.style.paddingTop = `${top + window.scrollY}px`;
    document.body.classList.add('pinned');
    details.hidden = !details.hidden;
    button.setAttribute('aria-expanded', String(!details.hidden));
  });
});
