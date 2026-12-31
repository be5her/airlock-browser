/** Steps of agents in Arabic. The history has them in English, in the grammar of `describe` in
 *  `airlock-core/src/history.rs`: the action, what it works on, and how. */
import { apart } from "../i18n";

const VERBS: [RegExp, string][] = [
  [/^navigate\b/, "الانتقال إلى"],
  [/^ask user\b/, "سؤالك:"],
  [/^sign in$/, "تسجيل الدخول ببيانات الدخول المحفوظة"],
  [/^wait(?= \d)/, "الانتظار"],
  [/^wait(?= )/, "انتظار"],
  [/^wait\b/, "الانتظار"],
  [/^click\b/, "النقر على"],
  [/^type\b/, "كتابة"],
  [/^select\b/, "اختيار"],
  [/^uncheck\b/, "إلغاء تحديد"],
  [/^check\b/, "تحديد"],
  [/^press\b/, "الضغط على"],
  [/^hover\b/, "التأشير على"],
  [/^scroll\b/, "التمرير"],
  [/^back\b/, "الرجوع"],
  [/^forward\b/, "الانتقال للأمام"],
  [/^reload\b/, "إعادة تحميل الصفحة"],
  [/^switch tab\b/, "الانتقال إلى علامة التبويب"],
  [/^close tab\b/, "إغلاق علامة التبويب"],
  [/^upload\b/, "رفع"],
];

const ROLES: { [role: string]: string } = {
  button: "الزر", link: "الرابط", textbox: "الحقل", searchbox: "حقل البحث", combobox: "القائمة", listbox: "القائمة",
  option: "الخيار", checkbox: "خانة الاختيار", radio: "زر الاختيار", switch: "المفتاح", tab: "علامة التبويب", menu: "القائمة",
  menuitem: "عنصر القائمة", menuitemcheckbox: "عنصر القائمة", menuitemradio: "عنصر القائمة", slider: "شريط التمرير",
  spinbutton: "الحقل الرقمي", img: "الصورة", image: "الصورة", heading: "العنوان", list: "القائمة", listitem: "عنصر القائمة",
  row: "الصف", cell: "الخلية", gridcell: "الخلية", dialog: "مربع الحوار", iframe: "الإطار", form: "النموذج", file: "حقل الملف",
};

/** How a step is done, which stands at its end. */
const ENDS: [RegExp, string][] = [
  [/ \(in tab t(\d+)\)$/, "في علامة التبويب $1"],
  [/ and accept a dialog$/, "مع قبول مربع الحوار"],
  [/ until it is gone$/, "حتى يختفي"],
  [/ in a new tab$/, "في علامة تبويب جديدة"],
  [/ and save files$/, "مع حفظ الملفات"],
  [/ twice$/, "مرتين"],
  [/ after what is there$/, "بعد النص الموجود"],
  [/ and press Enter$/, "ثم الضغط على Enter"],
  [/ (\d+) ms$/, "$1 مللي ثانية"],
  [/ \(number (\d+) of that name\)$/, "(رقم $1 بهذا الاسم)"],
];

const WAYS: { [way: string]: string } = { to: "إلى", up: "إلى الأعلى", down: "إلى الأسفل", left: "إلى اليسار", right: "إلى اليمين", top: "إلى البداية", bottom: "إلى النهاية", "(hidden)": "(مخفي)", expanded: "(مفتوح)", collapsed: "(مغلق)", checked: "(محدد)", selected: "(مختار)", disabled: "(معطّل)" };

/** What a step works on. Names and typed text are quoted, so all else is Airlock's. */
function object(rest: string): string {
  return rest
    .split(/((?:into )?(?:\w+ )?"(?:[^"\\]|\\.)*"?)/)
    .map((part) => {
      const m = /^(into )?(?:(\w+) )?(".*)$/s.exec(part);
      if (!m) {
        const bare = part.trim();
        if (!bare) return "";
        const word = (w: string) => WAYS[w] ?? ROLES[w] ?? apart(w);
        const [what, into] = bare.split(/(?:^| )into /s);
        const words = what!.split(" ");
        const known = words.every((w) => WAYS[w] ?? ROLES[w]) ? words.map(word).join(" ") : what && apart(what);
        return [known, into && `في ${word(into)}`].filter(Boolean).join(" ");
      }
      const role = m[2] === undefined ? "" : (ROLES[m[2]] ?? apart(m[2]));
      return [m[1] && "في", role, apart(m[3]!)].filter(Boolean).join(" ");
    })
    .filter(Boolean)
    .join(" ");
}

/** A step without refs, in Arabic, or `null` for an action that Airlock does not have. */
export function arabicStep(step: string): string | null {
  const ends: string[] = [];
  let rest = step;
  // A step can have several, but nothing after a quoted text belongs to it.
  for (let more = true; more; ) {
    more = false;
    for (const [end, ar] of ENDS) {
      const m = end.exec(rest);
      if (!m) continue;
      ends.unshift(ar.replace("$1", m[1] ?? ""));
      rest = rest.slice(0, m.index);
      more = true;
      break;
    }
  }
  // What is off is at the end, what it means belongs to the verb.
  rest = rest.replace(/^check\b(.*) off$/s, "uncheck$1");
  // A key is pressed in something.
  rest = rest.replace(/^(press \S+) (?=\w+(?: "|$))/, "$1 into ");
  // A page is scrolled one way, or something in it.
  rest = rest.replace(/^(scroll (?:up|down|left|right|top|bottom)) (?=\w)/, "$1 into ");
  const verb = VERBS.find(([r]) => r.test(rest));
  if (!verb) return null;
  return [verb[1], object(rest.replace(verb[0], "")), ...ends].filter(Boolean).join(" ");
}

const MODES: { [mode: string]: string } = {
  page: "قراءة الصفحة", changes: "النظر في ما تغيّر", network: "قراءة البيانات التي حمّلتها الصفحة", screenshot: "التقاط صورة للصفحة",
};

export function arabicLook(what: string): string | null {
  const [, mode = "", more = ""] = /^(\w+)(.*)$/s.exec(what) ?? [];
  const name = MODES[mode];
  if (!name) return null;
  const [, before = "", find, path] = /^(.*?)(?: find (".*?"))?(?: path (".*"))?$/s.exec(more) ?? [];
  const tab = / \(in tab t(\d+)\)$/.exec(before);
  return [
    name,
    object(tab ? before.slice(0, tab.index) : before),
    tab && `في علامة التبويب ${tab[1]}`,
    find && `بحثًا عن ${apart(find)}`,
    path && `في المسار ${apart(path)}`,
  ].filter(Boolean).join(" ");
}
