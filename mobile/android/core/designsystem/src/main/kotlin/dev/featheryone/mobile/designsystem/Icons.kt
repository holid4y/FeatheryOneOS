package dev.featheryone.mobile.designsystem

import androidx.annotation.DrawableRes
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource

object Symbols {
    @DrawableRes val back = R.drawable.ic_arrow_back
    @DrawableRes val home = R.drawable.ic_home
    @DrawableRes val clips = R.drawable.ic_movie
    @DrawableRes val folder = R.drawable.ic_folder
    @DrawableRes val system = R.drawable.ic_monitor_heart
    @DrawableRes val windows = R.drawable.ic_swap_horiz
    @DrawableRes val download = R.drawable.ic_download
    @DrawableRes val upload = R.drawable.ic_upload
    @DrawableRes val share = R.drawable.ic_share
    @DrawableRes val trash = R.drawable.ic_delete
    @DrawableRes val deleteForever = R.drawable.ic_delete_forever
    @DrawableRes val search = R.drawable.ic_search
    @DrawableRes val sort = R.drawable.ic_sort
    @DrawableRes val moreVert = R.drawable.ic_more_vert
    @DrawableRes val close = R.drawable.ic_close
    @DrawableRes val check = R.drawable.ic_check
    @DrawableRes val newFolder = R.drawable.ic_create_new_folder
    @DrawableRes val rename = R.drawable.ic_drive_file_rename_outline
    @DrawableRes val copy = R.drawable.ic_content_copy
    @DrawableRes val move = R.drawable.ic_drive_file_move
    @DrawableRes val visible = R.drawable.ic_visibility
    @DrawableRes val hidden = R.drawable.ic_visibility_off
    @DrawableRes val image = R.drawable.ic_image
    @DrawableRes val file = R.drawable.ic_description
    @DrawableRes val audioFile = R.drawable.ic_audio_file
    @DrawableRes val videoFile = R.drawable.ic_video_file
    @DrawableRes val filter = R.drawable.ic_filter_list
    @DrawableRes val recent = R.drawable.ic_history
    @DrawableRes val audioTrack = R.drawable.ic_audiotrack
    @DrawableRes val link = R.drawable.ic_link
    @DrawableRes val transfers = R.drawable.ic_swap_vert
    @DrawableRes val selectAll = R.drawable.ic_select_all
    @DrawableRes val up = R.drawable.ic_arrow_upward
    @DrawableRes val play = R.drawable.ic_play_arrow
    @DrawableRes val pause = R.drawable.ic_pause
    @DrawableRes val done = R.drawable.ic_cloud_done
    @DrawableRes val failed = R.drawable.ic_error_outline
    @DrawableRes val settings = R.drawable.ic_settings
    @DrawableRes val replay = R.drawable.ic_videocam
    @DrawableRes val mic = R.drawable.ic_mic
    @DrawableRes val micOff = R.drawable.ic_mic_off
    @DrawableRes val lock = R.drawable.ic_lock
    @DrawableRes val powerOff = R.drawable.ic_power_settings_new
    @DrawableRes val reboot = R.drawable.ic_restart_alt
    @DrawableRes val previous = R.drawable.ic_chevron_left
    @DrawableRes val next = R.drawable.ic_chevron_right
    @DrawableRes val lightMode = R.drawable.ic_light_mode
    @DrawableRes val darkMode = R.drawable.ic_dark_mode
    @DrawableRes val autoMode = R.drawable.ic_brightness_auto
    @DrawableRes val volume = R.drawable.ic_volume_up
    @DrawableRes val volumeOff = R.drawable.ic_volume_off
    @DrawableRes val speaker = R.drawable.ic_speaker
    @DrawableRes val game = R.drawable.ic_sports_esports
    @DrawableRes val cpu = R.drawable.ic_memory
    @DrawableRes val gpu = R.drawable.ic_developer_board
    @DrawableRes val ram = R.drawable.ic_memory_alt
    @DrawableRes val disk = R.drawable.ic_hard_drive
    @DrawableRes val warning = R.drawable.ic_warning
    @DrawableRes val error = R.drawable.ic_error
    @DrawableRes val ok = R.drawable.ic_check_circle
    @DrawableRes val refresh = R.drawable.ic_refresh
    @DrawableRes val desktop = R.drawable.ic_desktop_windows
    @DrawableRes val unlink = R.drawable.ic_link_off
    @DrawableRes val palette = R.drawable.ic_palette
    @DrawableRes val info = R.drawable.ic_info
    @DrawableRes val star = R.drawable.ic_star
    @DrawableRes val network = R.drawable.ic_lan
    @DrawableRes val cut = R.drawable.ic_content_cut
    @DrawableRes val crop = R.drawable.ic_crop
    @DrawableRes val edit = R.drawable.ic_movie_edit
    @DrawableRes val logo = R.drawable.featheryone_logo
}

@Composable
fun Symbol(@DrawableRes id: Int, contentDescription: String?, modifier: Modifier = Modifier,
           tint: Color = LocalContentColor.current) {
    Icon(painterResource(id), contentDescription, modifier, tint)
}
