package io.github.ruchitdonga.swift;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup.LayoutParams;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.io.IOException;
import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

/** The one screen: the files, the PCs, and the transfer. */
public final class MainActivity extends Activity {
    private static final int PICK = 1;

    private App app;
    private FrameLayout page;
    private Search search;
    private long searching;

    /** What this window sends. */
    private final List<Transfer.Source> files = new ArrayList<>();
    /** Being looked at in the background. */
    private int looking, unreadable;
    /** Asked for last; an older look that comes back late is ignored. */
    private int round;

    private LinearLayout chosen, pcs;
    private TextView help;
    private boolean remember = true;

    // The transfer on the screen.
    private Transfer shown;
    private Transfer.Stage stage;
    /** Whether showing notifications was asked for since the app opened. */
    private boolean asked;
    private ProgressBar bar;
    private TextView progress;

    private final Runnable watch = this::refresh;

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        app = (App) getApplication();
        page = new FrameLayout(this);
        page.setBackgroundColor(getColor(R.color.back));
        page.setOnApplyWindowInsetsListener(
                (v, i) -> {
                    v.setPadding(
                            i.getSystemWindowInsetLeft(), i.getSystemWindowInsetTop(),
                            i.getSystemWindowInsetRight(), i.getSystemWindowInsetBottom());
                    return i.consumeSystemWindowInsets();
                });
        setContentView(page);
        take(getIntent());
        refresh();
    }

    @Override
    protected void onNewIntent(Intent i) {
        super.onNewIntent(i);
        setIntent(i);
        take(i);
    }

    @Override
    protected void onStart() {
        super.onStart();
        App.watchers.add(watch);
        searching = Wire.now();
        search = new Search(Search.PORT, App::changed);
        search.start();
        // For the hint when nobody answers.
        page.postDelayed(watch, 5200);
        refresh();
    }

    @Override
    protected void onStop() {
        super.onStop();
        App.watchers.remove(watch);
        page.removeCallbacks(watch);
        search.end();
    }

    // ------------------------------------------------------------------
    // Files.

    /** Files shared from another app. */
    private void take(Intent i) {
        if (i == null || i.getAction() == null) return;
        Set<Uri> uris = new LinkedHashSet<>();
        try {
            if (Intent.ACTION_SEND.equals(i.getAction())) {
                Uri u = i.getParcelableExtra(Intent.EXTRA_STREAM);
                if (u != null) uris.add(u);
            } else if (Intent.ACTION_SEND_MULTIPLE.equals(i.getAction())) {
                List<Uri> v = i.getParcelableArrayListExtra(Intent.EXTRA_STREAM);
                if (v != null) for (Uri u : v) if (u != null) uris.add(u);
            } else {
                return;
            }
            CharSequence text = i.getCharSequenceExtra(Intent.EXTRA_TEXT);
            if (uris.isEmpty() && !TextUtils.isEmpty(text)) {
                files.clear();
                files.add(Files.text(text.toString()));
                return;
            }
        } catch (RuntimeException e) {
            // Another app's nonsense.
        }
        if (uris.isEmpty()) toast("There is nothing to send");
        else look(uris, false);
    }

    private void pick(String... types) {
        Intent i =
                new Intent(Intent.ACTION_OPEN_DOCUMENT)
                        .addCategory(Intent.CATEGORY_OPENABLE)
                        .setType(types.length == 1 ? types[0] : "*/*")
                        .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        if (types.length > 1) i.putExtra(Intent.EXTRA_MIME_TYPES, types);
        try {
            startActivityForResult(i, PICK);
        } catch (RuntimeException e) {
            toast("This phone has no file picker. Share files to Swift from another app.");
        }
    }

    @Override
    protected void onActivityResult(int what, int result, Intent i) {
        if (what != PICK || result != RESULT_OK || i == null) return;
        Set<Uri> uris = new LinkedHashSet<>();
        ClipData c = i.getClipData();
        if (c != null) for (int n = 0; n < c.getItemCount(); n++) uris.add(c.getItemAt(n).getUri());
        else if (i.getData() != null) uris.add(i.getData());
        uris.remove(null);
        look(uris, true);
    }

    private void look(Set<Uri> uris, boolean add) {
        List<Transfer.Source> old = add ? new ArrayList<>(files) : new ArrayList<>();
        for (Transfer.Source f : old) if (f instanceof Files.Picked) uris.remove(((Files.Picked) f).uri);
        int mine = ++round;
        looking = uris.size();
        unreadable = 0;
        files.clear();
        files.addAll(old);
        new Thread(
                        () -> {
                            List<Transfer.Source> v = new ArrayList<>();
                            int bad = 0;
                            for (Uri u : uris) {
                                try {
                                    v.add(Files.look(getContentResolver(), u));
                                } catch (IOException e) {
                                    bad++;
                                }
                            }
                            int lost = bad;
                            runOnUiThread(
                                    () -> {
                                        if (mine != round) return;
                                        files.addAll(v);
                                        looking = 0;
                                        unreadable = lost;
                                        refresh();
                                    });
                        },
                        "look")
                .start();
        refresh();
    }

    // ------------------------------------------------------------------
    // Sending.

    private void send(InetSocketAddress to, String name) {
        if (App.busy()) return;
        if (looking > 0) {
            toast("One moment: still reading the files");
            return;
        }
        if (files.isEmpty()) {
            toast("Choose files first");
            return;
        }
        SendService.start(this, new Transfer(to, name, new ArrayList<>(files), app, App::changed));
        refresh();
    }

    private void refresh() {
        Transfer t = App.transfer;
        if (t != shown || t != null && t.stage != stage || page.getChildCount() == 0) {
            shown = t;
            stage = t == null ? null : t.stage;
            page.removeAllViews();
            bar = null;
            page.addView(t == null ? home() : transfer(t));
            // The screen stays on while there is something to compare or see.
            if (Build.VERSION.SDK_INT >= 33 && stage == Transfer.Stage.MOVING && !asked) {
                // For the progress in the notifications. It works without, too.
                // Not earlier: the question would cover the code to compare.
                asked = true;
                requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 2);
            }
            if (App.busy()) getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            else getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }
        if (t == null) fill();
        else if (bar != null) moving(t);
    }

    // ------------------------------------------------------------------
    // The start: files and PCs.

    private View home() {
        LinearLayout v = column();
        v.setPadding(dp(20), dp(16), dp(20), dp(24));

        LinearLayout head = row();
        ImageView logo = new ImageView(this);
        logo.setImageResource(R.drawable.logo);
        head.addView(logo, new LinearLayout.LayoutParams(dp(44), dp(44)));
        LinearLayout names = column();
        names.setPadding(dp(14), 0, 0, 0);
        names.addView(text("Swift", 22, R.color.text, true));
        names.addView(text("Send files to your PC", 14, R.color.text2, false));
        head.addView(names);
        v.addView(head);

        chosen = column();
        v.addView(card(chosen), below(20));

        LinearLayout c = column();
        c.addView(text("Your PCs", 16, R.color.text, true));
        c.addView(new Radar(this), new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, dp(120)));
        pcs = column();
        c.addView(pcs);
        help = text("", 14, R.color.text2, false);
        help.setPadding(0, dp(12), 0, 0);
        c.addView(help);
        LinearLayout a = row();
        a.setPadding(0, dp(16), 0, 0);
        EditText e = new EditText(this);
        e.setHint("Or its address, like 192.168.1.20");
        e.setTextSize(15);
        e.setSingleLine(true);
        e.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        e.setImeOptions(EditorInfo.IME_ACTION_GO);
        e.setTextColor(getColor(R.color.text));
        e.setHintTextColor(getColor(R.color.text2));
        e.setPadding(dp(14), dp(12), dp(14), dp(12));
        e.setBackground(round(getColor(R.color.field), 12));
        e.setContentDescription("Address of the PC");
        a.addView(e, new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1));
        Runnable go =
                () -> {
                    InetSocketAddress to = Search.parse(e.getText().toString(), Search.PORT);
                    if (to == null) toast("Type an address in your own network, like 192.168.1.20");
                    else send(to, "PC");
                };
        e.setOnEditorActionListener(
                (x, y, z) -> {
                    go.run();
                    return true;
                });
        Button b = button("Connect", false, go);
        LinearLayout.LayoutParams p =
                new LinearLayout.LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT);
        p.leftMargin = dp(8);
        a.addView(b, p);
        c.addView(a);
        v.addView(card(c), below(14));
        return scroll(v);
    }

    /** What changes while the start is on the screen. */
    private void fill() {
        chosen.removeAllViews();
        boolean none = files.isEmpty() && looking == 0;
        if (none) {
            chosen.addView(text("What do you want to send?", 16, R.color.text, true));
        } else {
            long n = 0;
            StringBuilder names = new StringBuilder();
            for (int i = 0; i < files.size(); i++) {
                n += files.get(i).size();
                if (i < 3) names.append(i > 0 ? ", " : "").append(Search.cleanName(files.get(i).name()));
            }
            if (files.size() > 3) names.append(" and ").append(files.size() - 3).append(" more");
            chosen.addView(
                    text(
                            looking > 0
                                    ? "Reading " + Files.count(looking) + "…"
                                    : Files.count(files.size()) + "  ·  " + Files.size(n),
                            18, R.color.text, true));
            if (names.length() > 0) chosen.addView(text(names.toString(), 14, R.color.text2, false));
        }
        if (unreadable > 0) {
            chosen.addView(
                    text(Files.count(unreadable) + " can't be read and won't be sent", 14, R.color.danger, false));
        }
        LinearLayout r = row();
        r.setPadding(0, dp(14), 0, 0);
        r.addView(button(none ? "Photos, videos" : "Photos", none, () -> pick("image/*", "video/*")), half(0));
        r.addView(button("Files", none, () -> pick("*/*")), half(8));
        if (!none) {
            r.addView(
                    button(
                            "Clear", false,
                            () -> {
                                round++;
                                files.clear();
                                looking = unreadable = 0;
                                refresh();
                            }),
                    half(8));
        }
        chosen.addView(r);

        pcs.removeAllViews();
        List<Search.Peer> found = search == null ? new ArrayList<>() : search.peers();
        List<String[]> known = app.known();
        Set<String> here = new LinkedHashSet<>();
        for (Search.Peer p : found) {
            here.add(p.id);
            boolean k = app.secret(p.id) != null;
            pcs.addView(pc(p.id, p.name, k ? "Remembered" : "Tap to send", k, () -> send(p.addr, p.name)), below(8));
        }
        for (String[] k : known) {
            if (!here.contains(k[0])) {
                pcs.addView(
                        pc(k[0], k[1], "Not found right now", true,
                                () -> toast("Open Swift on " + k[1] + ", in the same Wi-Fi")),
                        below(8));
            }
        }
        if (!found.isEmpty()) help.setVisibility(View.GONE);
        else {
            help.setVisibility(View.VISIBLE);
            help.setText(
                    Wire.now() - searching < 5000
                            ? "Looking for PCs…"
                            : "No PC found yet. On the PC, open Swift and switch on \"Receive files\" in"
                                    + " Settings › Send over Wi-Fi. The phone and the PC must be in the same"
                                    + " Wi-Fi.");
        }
    }

    private View pc(String id, String name, String under, boolean known, Runnable go) {
        LinearLayout r = row();
        r.setPadding(dp(12), dp(10), dp(6), dp(10));
        r.setBackground(press(round(getColor(R.color.field), 14)));
        r.addView(badge(R.drawable.ic_pc, 40));
        LinearLayout t = column();
        t.setPadding(dp(12), 0, dp(8), 0);
        TextView n = text(name, 16, R.color.text, true);
        n.setSingleLine(true);
        n.setEllipsize(TextUtils.TruncateAt.END);
        t.addView(n);
        t.addView(text(under, 13, R.color.text2, false));
        r.addView(t, new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1));
        if (known) {
            Button f =
                    button(
                            "Forget", false,
                            () ->
                                    new AlertDialog.Builder(this)
                                            .setMessage("Forget " + name + "? Next time you compare the code again.")
                                            .setNegativeButton("Cancel", null)
                                            .setPositiveButton(
                                                    "Forget",
                                                    (d, w) -> {
                                                        app.forget(id);
                                                        refresh();
                                                    })
                                            .show());
            r.addView(f);
        }
        r.setOnClickListener(v -> go.run());
        return r;
    }

    // ------------------------------------------------------------------
    // The transfer.

    private View transfer(Transfer t) {
        LinearLayout v = column();
        v.setGravity(Gravity.CENTER_HORIZONTAL);
        v.setPadding(dp(24), dp(48), dp(24), dp(24));
        boolean failed = t.stage == Transfer.Stage.FAILED, done = t.stage == Transfer.Stage.DONE;
        v.addView(badge(done ? R.drawable.ic_done : R.drawable.ic_pc, 88));
        String title, under;
        switch (t.stage) {
            case CONNECTING:
                title = "Connecting to " + t.peer;
                under = "";
                break;
            case CHECK:
                title = "Is this " + t.peer + "?";
                under = "Look at the PC: it shows a code too. Go on only if both are the same.";
                break;
            case ASKED:
                title = "Waiting for " + t.peer;
                under = t.trusted ? "Accept the files there." : "Now click \"Accept\" there.";
                break;
            case MOVING:
                title = "Sending to " + t.peer;
                under = Files.count(t.files.size()) + "  ·  " + Files.size(t.bytes);
                break;
            case DONE:
                title = "Sent to " + t.peer;
                under = Files.count(t.files.size() - t.skipped) + "  ·  " + Files.size(t.done);
                break;
            default:
                title = "Not sent";
                under = t.error;
        }
        TextView h = text(title, 22, R.color.text, true);
        h.setGravity(Gravity.CENTER);
        h.setPadding(0, dp(20), 0, dp(6));
        v.addView(h);
        TextView u = text(under, 15, failed ? R.color.danger : R.color.text2, false);
        u.setGravity(Gravity.CENTER);
        v.addView(u);
        if (done && t.skipped > 0) {
            TextView s = text(Files.count(t.skipped) + " couldn't be read and stayed here", 15, R.color.danger, false);
            s.setGravity(Gravity.CENTER);
            v.addView(s);
        }
        LinearLayout.LayoutParams wide = below(28);
        switch (t.stage) {
            case CHECK:
                v.addView(digits(t.code), below(24));
                CheckBox c = new CheckBox(this);
                c.setText("Remember this PC (no code next time)");
                c.setTextColor(getColor(R.color.text));
                c.setTextSize(15);
                c.setButtonTintList(ColorStateList.valueOf(getColor(R.color.accent)));
                c.setChecked(remember);
                c.setOnCheckedChangeListener((x, on) -> remember = on);
                c.setMinHeight(dp(48));
                v.addView(c, below(16));
                v.addView(button("It's the same", true, () -> t.same(remember)), below(12));
                v.addView(button("Cancel", false, t::cancel), below(10));
                break;
            case MOVING:
                bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
                bar.setMax(1000);
                bar.setProgressTintList(ColorStateList.valueOf(getColor(R.color.accent)));
                v.addView(bar, wide);
                progress = text("", 14, R.color.text2, false);
                progress.setGravity(Gravity.CENTER);
                v.addView(progress, below(6));
                v.addView(button("Cancel", false, t::cancel), below(24));
                break;
            case DONE:
            case FAILED:
                if (failed && !files.isEmpty()) {
                    v.addView(button("Back", true, () -> close(false)), wide);
                } else {
                    v.addView(button("Done", true, () -> close(true)), wide);
                }
                break;
            default:
                ProgressBar b = new ProgressBar(this);
                b.setIndeterminateTintList(ColorStateList.valueOf(getColor(R.color.accent)));
                v.addView(b, wide);
                v.addView(button("Cancel", false, t::cancel), below(24));
        }
        return scroll(v);
    }

    /** Back to the start; `clear`: these files are sent. */
    private void close(boolean clear) {
        App.transfer = null;
        if (clear) files.clear();
        refresh();
    }

    private void moving(Transfer t) {
        bar.setProgress(t.bytes == 0 ? 1000 : (int) (t.done * 1000 / t.bytes));
        long ms = Math.max(1, Wire.now() - t.started);
        String s = Files.size(t.done) + " of " + Files.size(t.bytes);
        // The first moment says nothing about the speed.
        if (ms > 1000 && t.done > 0) {
            s += "  ·  " + Files.size(t.done * 1000 / ms) + "/s";
            long left = (t.bytes - t.done) * ms / t.done / 1000;
            if (left > 0) {
                s +=
                        left < 60
                                ? "  ·  " + left + " s left"
                                : String.format(Locale.ROOT, "  ·  %d min left", (left + 59) / 60);
            }
        }
        progress.setText(s);
    }

    private View digits(String code) {
        LinearLayout r = row();
        r.setGravity(Gravity.CENTER);
        r.setContentDescription("Code " + code.replaceAll("(.)", "$1 "));
        for (int i = 0; i < code.length(); i++) {
            TextView d = text(code.substring(i, i + 1), 28, R.color.text, true);
            d.setGravity(Gravity.CENTER);
            d.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            d.setBackground(round(getColor(R.color.card), 12));
            LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(dp(42), dp(56));
            p.leftMargin = i == 3 ? dp(18) : i == 0 ? 0 : dp(6);
            r.addView(d, p);
        }
        return r;
    }

    // ------------------------------------------------------------------
    // Pieces.

    private int dp(float n) {
        return Math.round(n * getResources().getDisplayMetrics().density);
    }

    private void toast(String s) {
        Toast.makeText(this, s, Toast.LENGTH_LONG).show();
    }

    private LinearLayout column() {
        LinearLayout v = new LinearLayout(this);
        v.setOrientation(LinearLayout.VERTICAL);
        return v;
    }

    private LinearLayout row() {
        LinearLayout v = new LinearLayout(this);
        v.setGravity(Gravity.CENTER_VERTICAL);
        return v;
    }

    private LinearLayout.LayoutParams below(int space) {
        LinearLayout.LayoutParams p =
                new LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        p.topMargin = dp(space);
        return p;
    }

    private LinearLayout.LayoutParams half(int space) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(0, LayoutParams.WRAP_CONTENT, 1);
        p.leftMargin = dp(space);
        return p;
    }

    private ScrollView scroll(View v) {
        // On tablets and sideways: not wider than is good to read.
        FrameLayout f = new FrameLayout(this);
        int w = Math.min(getResources().getDisplayMetrics().widthPixels, dp(560));
        f.addView(v, new FrameLayout.LayoutParams(w, LayoutParams.WRAP_CONTENT, Gravity.CENTER_HORIZONTAL));
        ScrollView s = new ScrollView(this);
        s.setFillViewport(true);
        s.addView(f);
        return s;
    }

    private View card(LinearLayout v) {
        v.setPadding(dp(18), dp(16), dp(18), dp(18));
        v.setBackground(round(getColor(R.color.card), 20));
        return v;
    }

    private TextView text(String s, int size, int color, boolean bold) {
        TextView v = new TextView(this);
        v.setText(s);
        v.setTextSize(size);
        v.setTextColor(getColor(color));
        if (bold) v.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        return v;
    }

    private GradientDrawable round(int color, int radius) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(color);
        d.setCornerRadius(dp(radius));
        return d;
    }

    private Drawable press(Drawable d) {
        return new RippleDrawable(ColorStateList.valueOf(getColor(R.color.press)), d, null);
    }

    private Button button(String s, boolean main, Runnable go) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setTextSize(15);
        b.setSingleLine(true);
        b.setMinHeight(dp(48));
        b.setMinimumHeight(dp(48));
        b.setMinWidth(0);
        b.setMinimumWidth(0);
        b.setPadding(dp(14), 0, dp(14), 0);
        b.setStateListAnimator(null);
        b.setTextColor(getColor(main ? R.color.on_accent : R.color.text));
        b.setBackground(press(round(getColor(main ? R.color.accent : R.color.button), 14)));
        b.setOnClickListener(v -> go.run());
        return b;
    }

    private View badge(int icon, int size) {
        ImageView v = new ImageView(this);
        v.setImageResource(icon);
        GradientDrawable d = round(getColor(R.color.tint), size);
        v.setBackground(d);
        int p = dp(size * 0.26f);
        v.setPadding(p, p, p, p);
        v.setLayoutParams(new LinearLayout.LayoutParams(dp(size), dp(size)));
        return v;
    }
}
