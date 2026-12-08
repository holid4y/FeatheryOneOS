package one.feathery.panel;

import android.graphics.Bitmap;
import android.net.Uri;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.BaseAdapter;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;
import android.widget.VideoView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/** PC files: roots (home folder, HDD...), folder navigation, thumbnails, an image and video
 * viewer, plus rename, new folder and trash wherever the root is writable. */
final class FilesScreen extends Screen {
    private static final int VIEWER_PX = 1024;

    private final LinearLayout roots;
    private final TextView where;
    private final TextView up;
    private final TextView newFolder;
    private final ListView list;
    private final TextView empty;
    private final FrameLayout body;
    private final Adapter adapter = new Adapter();
    private final List<JSONObject> items = new ArrayList<JSONObject>();
    private View viewer;
    private VideoView player;
    private String root;
    private String path = "";
    private String cursor;
    private boolean writable;
    private boolean loading;
    private boolean loaded;
    private int generation;

    FilesScreen(MainActivity app, Ui ui) {
        super(app, ui);
        LinearLayout column = Ui.column(app);
        column.setPadding(ui.dp(16), ui.dp(12), ui.dp(16), 0);
        roots = Ui.row(app);
        HorizontalScrollView scroll = new HorizontalScrollView(app);
        scroll.setHorizontalScrollBarEnabled(false);
        scroll.addView(roots);
        column.addView(scroll, new LinearLayout.LayoutParams(-1, ui.dp(48)));

        LinearLayout bar = Ui.row(app);
        up = ui.iconButton(app, Icons.ARROW_BACK, 44, ui.p.surfaceContainerHigh, ui.p.onSurface);
        up.setOnClickListener(v -> back());
        bar.addView(up, new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44)));
        where = ui.label(app, "", 15, ui.p.onSurfaceVariant, true);
        where.setPadding(ui.dp(12), 0, ui.dp(12), 0);
        where.setEllipsize(android.text.TextUtils.TruncateAt.START);
        bar.addView(where, new LinearLayout.LayoutParams(0, -2, 1));
        newFolder = ui.iconButton(app, Icons.CREATE_NEW_FOLDER, 44, ui.p.surfaceContainerHigh, ui.p.onSurface);
        newFolder.setOnClickListener(v -> askFolder());
        bar.addView(newFolder, new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44)));
        TextView refresh = ui.iconButton(app, Icons.REFRESH, 44, ui.p.surfaceContainerHigh, ui.p.onSurface);
        refresh.setOnClickListener(v -> open(path));
        LinearLayout.LayoutParams refreshLp = new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44));
        refreshLp.leftMargin = ui.dp(8);
        bar.addView(refresh, refreshLp);
        column.addView(bar, ui.below(8));

        body = new FrameLayout(app);
        list = new ListView(app);
        list.setDivider(null);
        list.setDividerHeight(ui.dp(6));
        list.setSelector(android.R.color.transparent);
        list.setOverScrollMode(View.OVER_SCROLL_NEVER);
        list.setPadding(0, ui.dp(10), 0, ui.dp(10));
        list.setClipToPadding(false);
        list.setAdapter(adapter);
        list.setOnItemClickListener((parent, view, position, id) -> tap(items.get(position)));
        list.setOnItemLongClickListener((parent, view, position, id) -> {
            menu(items.get(position));
            return true;
        });
        list.setOnScrollListener(new AbsListView.OnScrollListener() {
            @Override
            public void onScrollStateChanged(AbsListView view, int state) {
            }

            @Override
            public void onScroll(AbsListView view, int first, int visible, int total) {
                if (total > 0 && first + visible >= total - 6) more();
            }
        });
        body.addView(list, new FrameLayout.LayoutParams(-1, -1));
        empty = ui.label(app, "", 16, ui.p.onSurfaceVariant, false);
        empty.setGravity(Gravity.CENTER);
        body.addView(empty, new FrameLayout.LayoutParams(-1, -1));
        column.addView(body, new LinearLayout.LayoutParams(-1, 0, 1));
        addView(column, new FrameLayout.LayoutParams(-1, -1));
    }

    @Override
    void shown() {
        if (loaded) return;
        loaded = true;
        net().get("/v1/link/files/roots", (o, e) -> {
            if (o == null) {
                empty.setText(e);
                loaded = false;
                return;
            }
            JSONArray list = o.optJSONArray(Net.ITEMS);
            roots.removeAllViews();
            for (int i = 0; list != null && i < list.length(); i++) {
                JSONObject r = list.optJSONObject(i);
                if (r != null) addRoot(r);
            }
            if (root == null && list != null && list.length() > 0) {
                root = list.optJSONObject(0).optString("id");
                restyleRoots();
                open("");
            }
        });
    }

    private void addRoot(final JSONObject r) {
        String free = r.isNull("free") ? "" : "  ·  " + Format.size(r.optLong("free")) + " free";
        TextView chip = ui.chip(app, r.optString("label") + free, false);
        chip.setTag(r.optString("id"));
        chip.setOnClickListener(v -> {
            root = r.optString("id");
            restyleRoots();
            open("");
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, ui.dp(44));
        lp.rightMargin = ui.dp(8);
        roots.addView(chip, lp);
    }

    private void restyleRoots() {
        for (int i = 0; i < roots.getChildCount(); i++) {
            TextView chip = (TextView) roots.getChildAt(i);
            boolean on = chip.getTag().equals(root);
            chip.setTextColor(on ? ui.p.onPrimary : ui.p.onSurface);
            ui.makeButton(chip, on ? ui.p.primary : ui.p.surfaceContainerHigh, 22);
        }
    }

    @Override
    boolean back() {
        if (viewer != null) {
            closeViewer();
            return true;
        }
        if (path.isEmpty()) return false;
        int cut = path.lastIndexOf('/');
        open(cut < 0 ? "" : path.substring(0, cut));
        return true;
    }

    private void open(String folder) {
        path = folder;
        cursor = null;
        items.clear();
        adapter.notifyDataSetChanged();
        generation++;
        where.setText(path.isEmpty() ? "/" : "/" + path);
        Ui.setLook(up, !path.isEmpty());
        empty.setText("");
        loading = false;
        more();
    }

    private void more() {
        if (root == null || loading || (cursor == null && !items.isEmpty())) return;
        loading = true;
        final int asked = generation;
        String q = "/v1/link/files/list?root=" + Uri.encode(root) + "&path=" + Uri.encode(path)
                + (cursor != null ? "&cursor=" + Uri.encode(cursor) : "");
        net().get(q, (o, e) -> {
            if (asked != generation) return;
            loading = false;
            if (o == null) {
                empty.setText(e);
                return;
            }
            writable = o.optBoolean("writable");
            Ui.setLook(newFolder, writable);
            JSONArray page = o.optJSONArray("items");
            for (int i = 0; page != null && i < page.length(); i++) items.add(page.optJSONObject(i));
            cursor = o.isNull("cursor") ? null : o.optString("cursor");
            empty.setText(items.isEmpty() ? "Empty folder" : "");
            adapter.notifyDataSetChanged();
        });
    }

    private String child(JSONObject item) {
        return path.isEmpty() ? item.optString("name") : path + "/" + item.optString("name");
    }

    private String query(JSONObject item) {
        return "?root=" + Uri.encode(root) + "&path=" + Uri.encode(child(item));
    }

    private void tap(JSONObject item) {
        if ("dir".equals(item.optString("type"))) {
            open(child(item));
            return;
        }
        String mime = item.optString("mime");
        if (mime.startsWith("image/")) showImage(item);
        else if (mime.startsWith("video/")) showVideo(item);
        else menu(item);
    }

    private void menu(final JSONObject item) {
        if (!writable) {
            app.toast("This folder is read-only.");
            return;
        }
        app.overlay().menu(item.optString("name"), new String[]{"Rename", "Move to trash"},
                new String[]{Icons.DRIVE_FILE_RENAME_OUTLINE, Icons.DELETE}, index -> {
                    if (index == 0) askRename(item);
                    else askTrash(item);
                });
    }

    private void askRename(final JSONObject item) {
        app.overlay().askText("New name", item.optString("name"), "Rename", (name, cancel) -> {
            if (name == null || name.trim().isEmpty()) return;
            JSONObject body = Js.obj("root", root, "path", child(item), "new_name", name.trim());
            net().post("/v1/link/files/rename", body, (r, e) -> reloadAfter(e));
        });
    }

    private void askTrash(final JSONObject item) {
        app.overlay().confirm("Move to trash?", item.optString("name"), "Trash", true, () -> {
            JSONArray list = new JSONArray();
            list.put(Js.obj("root", root, "path", child(item)));
            net().post("/v1/link/files/trash", Js.obj("items", list), (r, e) -> reloadAfter(e));
        });
    }

    private void askFolder() {
        app.overlay().askText("New folder", "", "Create", (name, cancel) -> {
            if (name == null || name.trim().isEmpty()) return;
            JSONObject body = Js.obj("root", root, "path", path, "name", name.trim());
            net().post("/v1/link/files/mkdir", body, (r, e) -> reloadAfter(e));
        });
    }

    private void reloadAfter(String error) {
        if (error != null) app.toast(error);
        open(path);
    }

    private FrameLayout viewerFrame(JSONObject item) {
        FrameLayout frame = new FrameLayout(app);
        frame.setBackgroundColor(0xff000000);
        frame.setClickable(true);
        TextView close = ui.iconButton(app, Icons.CLOSE, 48, ui.p.surfaceContainerHigh, ui.p.onSurface);
        close.setOnClickListener(v -> closeViewer());
        FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(ui.dp(48), ui.dp(48), Gravity.END);
        lp.setMargins(0, ui.dp(10), ui.dp(10), 0);
        TextView name = ui.label(app, item.optString("name"), 15, 0xffffffff, true);
        FrameLayout.LayoutParams nameLp = new FrameLayout.LayoutParams(-2, -2, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        nameLp.bottomMargin = ui.dp(12);
        frame.addView(name, nameLp);
        frame.addView(close, lp);
        return frame;
    }

    private void showImage(JSONObject item) {
        FrameLayout frame = viewerFrame(item);
        final ImageView image = new ImageView(app);
        image.setScaleType(ImageView.ScaleType.FIT_CENTER);
        frame.addView(image, 0, new FrameLayout.LayoutParams(-1, -1));
        net().image("/v1/link/files/thumb" + query(item) + "&size=" + VIEWER_PX, VIEWER_PX,
                (Bitmap b, String e) -> {
                    if (b != null) image.setImageBitmap(b);
                    else app.toast(e);
                });
        showViewer(frame);
    }

    private void showVideo(JSONObject item) {
        FrameLayout frame = viewerFrame(item);
        player = new VideoView(app);
        frame.addView(player, 0, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
        player.setOnPreparedListener(mp -> player.start());
        player.setOnErrorListener((mp, what, extra) -> {
            app.toast("The tablet cannot play this video.");
            return true;
        });
        player.setOnClickListener(v -> {
            if (player.isPlaying()) player.pause();
            else player.start();
        });
        net().media("/v1/link/files/content" + query(item) + "&inline=1", (url, e) -> {
            if (url != null && player != null) player.setVideoURI(Uri.parse(url), net().authHeaders());
        });
        showViewer(frame);
    }

    private void showViewer(View v) {
        closeViewer();
        viewer = v;
        body.addView(v, new FrameLayout.LayoutParams(-1, -1));
    }

    private void closeViewer() {
        if (player != null) {
            player.stopPlayback();
            player = null;
        }
        if (viewer != null) body.removeView(viewer);
        viewer = null;
    }

    private final class Adapter extends BaseAdapter {
        @Override
        public int getCount() {
            return items.size();
        }

        @Override
        public Object getItem(int position) {
            return items.get(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View convert, ViewGroup parent) {
            Row row = convert == null ? new Row() : (Row) convert.getTag();
            row.bind(items.get(position));
            return row.root;
        }
    }

    /** One row: icon or thumbnail, name and details. */
    private final class Row {
        final LinearLayout root = Ui.row(app);
        final FrameLayout lead = new FrameLayout(app);
        final TextView icon = ui.icon(app, Icons.DESCRIPTION, 26, ui.p.onSurfaceVariant, true);
        final ImageView thumb = new ImageView(app);
        final TextView name = ui.label(app, "", 15, ui.p.onSurface, true);
        final TextView info = ui.label(app, "", 13, ui.p.onSurfaceVariant, false);
        String key;

        Row() {
            root.setTag(this);
            root.setBackground(ui.rect(ui.p.surfaceContainer, 14));
            root.setPadding(ui.dp(10), ui.dp(8), ui.dp(14), ui.dp(8));
            root.setMinimumHeight(ui.dp(60));
            lead.setBackground(ui.rect(ui.p.surfaceContainerHigh, 10));
            lead.setClipToOutline(true);
            lead.addView(icon, new FrameLayout.LayoutParams(-1, -1));
            thumb.setScaleType(ImageView.ScaleType.CENTER_CROP);
            lead.addView(thumb, new FrameLayout.LayoutParams(-1, -1));
            root.addView(lead, new LinearLayout.LayoutParams(ui.dp(44), ui.dp(44)));
            LinearLayout text = Ui.column(app);
            text.setPadding(ui.dp(12), 0, 0, 0);
            text.addView(name);
            text.addView(info, ui.below(3));
            root.addView(text, new LinearLayout.LayoutParams(0, -2, 1));
        }

        void bind(JSONObject item) {
            final String k = FilesScreen.this.root + "|" + child(item);
            key = k;
            boolean dir = "dir".equals(item.optString("type"));
            String mime = item.optString("mime");
            Ui.setIcon(icon, dir ? Icons.FOLDER : mime.startsWith("image/") ? Icons.IMAGE
                    : mime.startsWith("video/") ? Icons.VIDEO_FILE
                    : mime.startsWith("audio/") ? Icons.AUDIO_FILE : Icons.DESCRIPTION, true);
            icon.setTextColor(dir ? ui.p.primary : ui.p.onSurfaceVariant);
            name.setText(item.optString("name"));
            String when = item.optString("mtime");
            String day = when.length() >= 10 ? when.substring(0, 10) : "";
            info.setText(dir ? day : Format.size(item.optLong("size")) + (day.isEmpty() ? "" : "  ·  " + day));
            thumb.setImageDrawable(null);
            if (item.optBoolean("thumb")) {
                net().image("/v1/link/files/thumb" + query(item) + "&size=128", ui.dp(44),
                        (Bitmap b, String e) -> {
                            if (b != null && k.equals(key)) thumb.setImageBitmap(b);
                        });
            }
        }
    }
}
