// The made-up blocks and channels of the small app on the page. The images are in
// `images/small` for the grid and in `images/large` for an open block, by `id`.

export const BLOCKS = [
  { id: 'wave', name: 'The Great Wave', w: 900, h: 604, file: 'JPG, 256 KB', about: 'sea wave water boat boats mountain fuji japan hokusai print', hues: 'blue yellow', day: '27 Dec 2026' },
  { id: 'thorn', name: 'Blackthorn, 1892', w: 900, h: 873, file: 'JPG, 321 KB', about: 'flowers pattern wallpaper morris plants spring', hues: 'green red blue', day: '26 Dec 2026' },
  { id: 'chair', name: 'Chair no. 3', w: 660, h: 780, file: 'JPG, 19 KB', about: 'chair furniture drawing seat', hues: 'blue grey', day: '25 Dec 2026' },
  { id: 'jelly', name: 'Discomedusae', w: 627, h: 900, file: 'JPG, 350 KB', about: 'jellyfish medusa sea animals haeckel drawing', hues: 'blue orange red', day: '24 Dec 2026' },
  { id: 'note', name: 'Note to self', text: 'A collection is a slow question. Each new thing changes the question a little, and the old things answer again.', about: '', hues: '', day: '23 Nov 2026' },
  { id: 'ferns', name: 'Ferns, cyanotype', w: 698, h: 900, file: 'JPG, 244 KB', about: 'blue ferns fern plants leaves atkins print specimen of cyanotype', hues: 'blue', day: '22 Nov 2026' },
  { id: 'rome', name: 'Rome, 1748', w: 850, h: 900, file: 'JPG, 505 KB', about: 'map city streets plan nolli buildings', hues: 'grey', day: '21 Nov 2026' },
  { id: 'poster', name: 'Poster, lower case', w: 600, h: 840, file: 'JPG, 36 KB', about: 'letter g type typography red', hues: 'red', day: '20 Nov 2026' },
  { id: 'linen', name: 'Linen samples', w: 900, h: 870, file: 'JPG, 266 KB', about: 'cloth fabric textile woven', hues: 'brown grey', day: '19 Oct 2026' },
  { id: 'files', name: 'Old file manager', w: 900, h: 630, file: 'JPG, 43 KB', about: 'computer window folders interface screen', hues: 'green grey', day: '18 Oct 2026' },
  { id: 'wall', name: 'Wall, no mortar', w: 668, h: 900, file: 'JPG, 283 KB', about: 'stone stones masonry rock ashlar', hues: 'grey blue', day: '17 Oct 2026' },
  { id: 'rose', name: 'Rose Mousse', w: 900, h: 610, file: 'JPG, 294 KB', about: 'pattern fabric flowers pink textile', hues: 'red grey', day: '16 Oct 2026' },
  { id: 'tiles', name: 'Two panels of tiles', w: 710, h: 900, file: 'JPG, 384 KB', about: 'pattern flowers birds persian garden', hues: 'blue yellow green', day: '15 Sep 2026' },
  { id: 'stair', name: 'Stair behind the library', w: 900, h: 600, file: 'JPG, 17 KB', about: 'stairs steps concrete', hues: 'brown grey', day: '14 Sep 2026' },
  { id: 'birds', name: 'Trochilidae', w: 642, h: 900, file: 'JPG, 342 KB', about: 'birds hummingbirds animals haeckel forest', hues: 'green red', day: '13 Sep 2026' },
  { id: 'pteris', name: 'Pteris aquilina', w: 662, h: 900, file: 'JPG, 230 KB', about: 'blue ferns fern plants leaves atkins cyanotype', hues: 'blue', day: '12 Sep 2026' },
  { id: 'tulip', name: 'Tulip, 1875', w: 900, h: 859, file: 'JPG, 429 KB', about: 'pattern fabric flowers morris textile', hues: 'yellow brown', day: '11 Aug 2026' },
  { id: 'shells', name: 'Prosobranchia', w: 641, h: 900, file: 'JPG, 254 KB', about: 'shells sea snails haeckel black', hues: 'grey', day: '10 Aug 2026' },
  { id: 'pool', name: 'Pool, early morning', w: 900, h: 600, file: 'JPG, 51 KB', about: 'water swimming ladder tiles', hues: 'blue green', day: '9 Aug 2026' },
  { id: 'record', name: 'Record cover, side B', w: 720, h: 720, file: 'JPG, 66 KB', about: 'circles music pattern orange', hues: 'blue orange', day: '8 Aug 2026' },
  { id: 'sea', name: 'Tide table', text: 'High water at 6:12 and 18:40. Walk to the far rock before noon. Take the small net.', about: '', hues: '', day: '7 Jul 2026' },
  { id: 'draw', name: 'On names', text: 'Finish the drawing before you name it. A name closes the door.', about: '', hues: '', day: '6 Jul 2026' },
];

// A channel with an owner is one that the user follows.
export const CHANNELS = [
  { id: 'cut', name: 'Cut to fit', mark: '#4DBE46', has: ['wave', 'thorn', 'chair', 'jelly', 'note', 'ferns', 'rome', 'poster', 'linen', 'files', 'wall', 'rose', 'tiles', 'stair', 'birds', 'pteris', 'tulip', 'shells'] },
  { id: 'coast', name: 'By the sea', mark: '#4DBE46', has: ['wave', 'jelly', 'sea', 'shells', 'pool'] },
  { id: 'patterns', name: 'Patterns', mark: '#B4B4B4', has: ['thorn', 'rose', 'tulip', 'tiles', 'record', 'linen'] },
  { id: 'plants', name: 'Plants', mark: '#E5685F', has: ['ferns', 'thorn', 'pteris', 'tulip'] },
  { id: 'walls', name: 'Walls and stairs', mark: '#B4B4B4', has: ['wall', 'stair', 'rome', 'draw', 'pool'] },
  { id: 'field', name: 'Field notes', owner: 'Tom Hale', mark: '#4DBE46', has: ['birds', 'jelly', 'pteris', 'shells', 'ferns'] },
  { id: 'quiet', name: 'Quiet interfaces', owner: 'Kate Lowe', mark: '#B4B4B4', has: ['files', 'poster', 'record'] },
];
