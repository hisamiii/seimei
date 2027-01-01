package com.hisamiowo.seimei

import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View

/** Tasteful tactile feedback using platform constants with API level fallbacks. */
object Haptics {
  fun confirm(v: View) {
    v.performHapticFeedback(
      if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM
      else HapticFeedbackConstants.VIRTUAL_KEY
    )
  }

  fun reject(v: View) {
    v.performHapticFeedback(
      if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT
      else HapticFeedbackConstants.VIRTUAL_KEY
    )
  }

  fun segment(v: View) {
    if (Build.VERSION.SDK_INT >= 34) v.performHapticFeedback(HapticFeedbackConstants.SEGMENT_TICK)
    else v.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
  }

  fun clock(v: View) {
    if (Build.VERSION.SDK_INT >= 34) v.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    else v.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
  }

  fun toggle(v: View, on: Boolean) {
    if (Build.VERSION.SDK_INT >= 34) {
      v.performHapticFeedback(if (on) HapticFeedbackConstants.TOGGLE_ON else HapticFeedbackConstants.TOGGLE_OFF)
    } else {
      v.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
    }
  }
}
