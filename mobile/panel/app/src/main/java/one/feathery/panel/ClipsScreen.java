package one.feathery.panel;

import android.graphics.Bitmap;
import android.net.Uri;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.BaseAdapter;
import android.widget.FrameLayout;
import android.widget.GridView;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/** Clips: per-game tabs, a thumbnail grid (loads more near the end) and the editor. */
final class ClipsScreen extends Screen {
    private final LinearLayout games;
    private final GridView grid;
    private final TextView empty;
    private final Adapter adapter = new Adapter();
    private final List<JSONObject> clips = new ArrayList<JSONObject>();
    private final FrameLayout body;
    private ClipEditor editor;
    private String game;
    private String cursor;
    private boolean loading;
    private boolean loaded;

    ClipsScreen(MainActivity app, Ui ui) {
        super(app, ui);
        LinearLayout root = Ui.column(app);
        root.setPadding(ui.dp(16), ui.dp(12), ui.dp(16), 0);
        games = Ui.row(app);
        HorizontalScrollView scroll = new HorizontalScrollView(app);
        scroll.setHorizontalScrollBarEnabled(false);
        scroll.addView(games);
        root.addView(scroll, new LinearLayout.LayoutParams(-1, ui.dp(48)));
        body = new FrameLayout(app);
        grid = new GridView(app);
        grid.setNumColumns(4);
        grid.setHorizontalSpacing(ui.dp(12));
        grid.setVerticalSpacing(ui.dp(12));
        grid.setPadding(0, ui.dp(12), 0, ui.dp(12));
        grid.setClipToPadding(false);
        grid.setSelector(android.R.color.transparent);
        grid.setOverScrollMode(View.OVER_SCROLL_NEVER);
        grid.setAdapter(adapter);
        grid.setOnItemClickListener((parent, view, position, id) -> open(clips.get(position)));
        grid.setOnScrollListener(new AbsListView.OnScrollListener() {
            @Override
            public void onScrollStateChanged(AbsListView view, int state) {
            }

            @Override
            public void onScroll(AbsListView view, int first, int visible, int total) {
                if (total > 0 && first + visible >= total - 4) loadMore();
            }
        });
        body.addView(grid, new FrameLayout.LayoutParams(-1, -1));
        empty = ui.label(app, "", 16, ui.p.onSurfaceVariant, false);
        empty.setGravity(android.view.Gravity.CENTER);
        body.addView(empty, new FrameLayout.LayoutParams(-1, -1));
        root.addView(body, new LinearLayout.LayoutParams(-1, 0, 1));
        addView(root, new FrameLayout.LayoutParams(-1, -1));
    }

    @Override
    void shown() {
        if (!loaded) reload();
    }

    @Override
    boolean back() {
        if (editor == null) return false;
        closeEditor();
        return true;
    }

    void reload() {
        loaded = true;
        net().get("/v1/link/clips/games", (o, e) -> {
            if (o == null) {
                empty.setText(e);
                return;
            }
            games.removeAllViews();
            addGameChip("All", null);
            JSONArray list = o.optJSONArray(Net.ITEMS);
            for (int i = 0; list != null && i < list.length(); i++) {
                JSONObject g = list.optJSONObject(i);
                if (g == null || g.isNull("game")) continue;
                addGameChip(g.optString("game") + " · " + g.optInt("count"), g.optString("game"));
            }
        });
        clips.clear();
        cursor = null;
        adapter.notifyDataSetChanged();
        loadMore();
    }

    private void addGameChip(String label, final String value) {
        boolean on = value == null ? game == null : value.equals(game);
        TextView chip = ui.chip(app, label, on);
        chip.setOnClickListener(v -> {
            game = value;
            reload();
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, ui.dp(44));
        lp.rightMargin = ui.dp(8);
        games.addView(chip, lp);
    }

    private void loadMore() {
        if (loading || (cursor == null && !clips.isEmpty())) return;
        loading = true;
        StringBuilder path = new StringBuilder("/v1/link/clips?");
        if (game != null) path.append("game=").append(Uri.encode(game)).append('&');
        if (cursor != null) path.append("cursor=").append(Uri.encode(cursor));
        net().get(path.toString(), (o, e) -> {
            loading = false;
            if (o == null) {
                empty.setText(e);
                return;
            }
            JSONArray items = o.optJSONArray("items");
            for (int i = 0; items != null && i < items.length(); i++) clips.add(items.optJSONObject(i));
            cursor = o.isNull("cursor") ? null : o.optString("cursor");
            empty.setText(clips.isEmpty() ? "No clips yet. Save one with F8 or from Home." : "");
            adapter.notifyDataSetChanged();
        });
    }

    private void open(JSONObject clip) {
        editor = new ClipEditor(this, clip);
        body.addView(editor, new FrameLayout.LayoutParams(-1, -1));
        grid.setVisibility(View.INVISIBLE);
    }

    void closeEditor() {
        if (editor == null) return;
        editor.release();
        body.removeView(editor);
        editor = null;
        grid.setVisibility(View.VISIBLE);
    }

    /** The clip was trashed or a new trim was saved: the list changes. */
    void changed() {
        closeEditor();
        reload();
    }

    private final class Adapter extends BaseAdapter {
        @Override
        public int getCount() {
            return clips.size();
        }

        @Override
        public Object getItem(int position) {
            return clips.get(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View convert, ViewGroup parent) {
            Cell cell = convert == null ? new Cell() : (Cell) convert.getTag();
            cell.bind(clips.get(position));
            return cell.root;
        }
    }

    /** One grid cell: 16:9 thumbnail, name and duration. */
    private final class Cell {
        final LinearLayout root = Ui.column(app);
        final ImageView thumb = new ImageView(app);
        final TextView name = ui.label(app, "", 14, ui.p.onSurface, true);
        final TextView info = ui.label(app, "", 12, ui.p.onSurfaceVariant, false);
        String id;

        Cell() {
            root.setTag(this);
            root.setBackground(ui.rect(ui.p.surfaceContainer, 16));
            root.setPadding(ui.dp(8), ui.dp(8), ui.dp(8), ui.dp(10));
            thumb.setScaleType(ImageView.ScaleType.CENTER_CROP);
            thumb.setBackground(ui.rect(ui.p.surfaceContainerHigh, 10));
            thumb.setClipToOutline(true);
            root.addView(thumb, new LinearLayout.LayoutParams(-1, ui.dp(110)));
            root.addView(name, ui.below(8));
            root.addView(info, ui.below(4));
        }

        void bind(JSONObject clip) {
            final String clipId = clip.optString("id");
            id = clipId;
            name.setText(clip.optString("name"));
            double seconds = clip.optDouble("duration", -1);
            info.setText((seconds >= 0 ? Format.clock(seconds) + " · " : "")
                    + Format.size(clip.optLong("size")));
            thumb.setImageDrawable(null);
            net().image("/v1/link/clips/" + Uri.encode(clipId) + "/thumb?size=256", ui.dp(200),
                    (Bitmap b, String e) -> {
                        if (b != null && clipId.equals(id)) thumb.setImageBitmap(b);
                    });
        }
    }
}
