// Самодостаточные SVG для экранов библиотеки и подключения.
(() => {
  const ink = '#232527';
  const paper = '#fafaf6';
  const lime = '#d8fa70';
  const violet = '#b7adff';
  const mint = '#85dec0';

  const petals = `
    <path fill="#ded9ff" d="M76 84C64 37 121 18 151 49C162 6 227 9 234 54
      C274 21 319 64 291 104C347 109 335 175 284 169C296 217 238 234 207 202
      C185 244 133 232 130 198C80 231 43 182 74 152C19 145 29 82 76 84Z"/>`;

  const band = `
    <rect x="-38" y="-115" width="76" height="230" rx="14" fill="${ink}"/>
    <rect x="-38" y="-116" width="72" height="228" rx="13" fill="#45484b"
      stroke="${ink}" stroke-width="2.5"/>
    <path stroke="#65676a" stroke-width="2" fill="none"
      d="M-33-83V-102Q-33-111-24-111H13M-33 82V99Q-33 107-24 107"/>
    <path stroke="#303236" stroke-width="3" d="M27-107V101"/>
    <path stroke="${ink}" stroke-width="8" d="M-7 92H3M-7 104H3"/>
    <path stroke="#64686c" stroke-width="1.5" d="M-7 96H3M-7 108H3"/>
    <path fill="#303236" stroke="${ink}" stroke-width="2.5"
      d="M-53-48L-45-78Q-44-83-37-83H37Q44-83 45-78L53-48V48L45 78Q44 83 37 83
      H-37Q-44 83-45 78L-53 48Z"/>
    <path stroke="#7c8085" stroke-width="2" fill="none"
      d="M-45-66L-42-76Q-41-80-37-80H36M-45 66L-42 76Q-41 80-37 80H-16"/>`;

  const caseAndCrown = `
    <rect x="72" y="-13" width="16" height="26" rx="5" fill="#5b6065"
      stroke="${ink}" stroke-width="3"/>
    <path stroke="${ink}" stroke-width="1.8" d="M80-8H87M80-4H87M80 0H87M80 4H87M80 8H87"/>
    <path stroke="${lime}" stroke-width="2" d="M79-10V10"/>
    <circle cx="2" cy="4" r="77" fill="#18191b"/>
    <circle r="77" fill="#565b60" stroke="${ink}" stroke-width="3"/>
    <path fill="none" stroke="#adafb6" stroke-width="2.5"
      d="M-74 0A74 74 0 0 1 43-60M74 0A74 74 0 0 1 48 56"/>
    <circle r="70" fill="#151619" stroke="#303237" stroke-width="3"/>
    <path fill="none" stroke="#424448" stroke-width="1.5" d="M-65-5A65 65 0 0 1 21-62"/>`;

  const reader = `
    <path fill="${lime}" d="M-2-34Q-15-44-36-40Q-40-39-40-35V9Q-40 13-36 12Q-15 9-2 18Z
      M2-34Q15-44 36-40Q40-39 40-35V9Q40 13 36 12Q15 9 2 18Z"/>
    <path fill="${ink}" d="M20-41L20-19L26-24L32-20V-41Z"/>
    <path stroke="#779040" fill="none" stroke-width="2.5"
      d="M-31-27Q-20-28-11-24M-31-18Q-20-19-11-15M-31-9Q-24-10-19-8"/>
    <path stroke="${paper}" stroke-width="5.5" d="M-28 31H28"/>
    <path stroke="${violet}" stroke-width="5.5" d="M-17 42H17"/>`;

  const offline = `
    <g transform="rotate(16)" stroke-width="7" fill="none">
      <path stroke="${violet}" d="M0-16V-42L21-21L11-11M-22 22L0 0V42L21 21"/>
      <path stroke="${paper}" d="M-32-32L32 32"/>
    </g>`;

  function watch(screen) {
    return `<g transform="translate(178 125) rotate(-16)">${band}${caseAndCrown}${screen}</g>`;
  }

  const scenes = {
    connect: ['Часы с открытой книгой на экране', watch(reader)],
    offline: ['Bluetooth недоступен', watch(offline)],
  };

  window.art = function (kind) {
    const [label, content] = scenes[kind] || scenes.connect;
    return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 360 250" role="img"
      aria-label="${label}" stroke-linecap="round" stroke-linejoin="round">
      ${petals}${content}
    </svg>`;
  };
})();
