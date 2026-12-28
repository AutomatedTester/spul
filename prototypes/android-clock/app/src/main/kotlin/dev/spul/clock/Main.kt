// What an app does with time, with nothing of Spul in it. Each case sets
// something to happen `due` seconds from now, and writes down when it did, by
// four clocks of its own.
package dev.spul.clock

import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ObjectAnimator
import android.animation.ValueAnimator
import android.app.AlarmManager
import android.os.Bundle
import android.os.CountDownTimer
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.Choreographer
import android.view.View
import android.view.animation.AlphaAnimation
import android.view.animation.Animation
import android.view.animation.LinearInterpolator
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeOut
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.ComposeView
import java.io.File
import java.util.Timer
import java.util.TimerTask
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

class Main : ComponentActivity() {
    private lateinit var notes: File
    private val date = System.currentTimeMillis()
    private val nano = System.nanoTime()
    private val up = SystemClock.uptimeMillis()
    private val elapsed = SystemClock.elapsedRealtimeNanos()

    @Synchronized
    fun note(name: String, at: Float? = null) {
        val line = JSONObject()
        line.put("case", name)
        line.put("date", (System.currentTimeMillis() - date) / 1e3)
        line.put("nano", (System.nanoTime() - nano) / 1e9)
        line.put("up", (SystemClock.uptimeMillis() - up) / 1e3)
        line.put("elapsed", (SystemClock.elapsedRealtimeNanos() - elapsed) / 1e9)
        at?.let { line.put("at", it.toDouble()) }
        notes.appendText("$line\n")
    }
    private fun ended(name: String) = object : AnimatorListenerAdapter() {
        override fun onAnimationEnd(a: Animator) = note(name)
    }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        notes = File(filesDir, "notes")
        val ms = intent.getIntExtra("due", 30) * 1000L
        val column = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(40, 200, 40, 40) }
        val boxes = List(4) { TextView(this).apply { text = "box $it" }.also(column::addView) }
        column.addView(ComposeView(this).apply { setContent { Composed(ms) } })
        setContentView(column)
        column.post { start(ms, boxes) }
    }

    @OptIn(FlowPreview::class)
    private fun start(ms: Long, boxes: List<View>) {
        val main = Handler(Looper.getMainLooper())
        main.postDelayed({ note("Handler.postDelayed, main") }, ms)
        val thread = HandlerThread("cases").apply { start() }
        Handler(thread.looper).postDelayed({ note("Handler.postDelayed, a thread of its own") }, ms)
        boxes[0].postDelayed({ note("View.postDelayed") }, ms)
        object : CountDownTimer(ms, 1000) {
            override fun onTick(left: Long) {}
            override fun onFinish() = note("CountDownTimer")
        }.start()
        Timer().schedule(object : TimerTask() { override fun run() = note("java.util.Timer") }, ms)
        Executors.newSingleThreadScheduledExecutor().schedule({ note("ScheduledExecutorService") }, ms, TimeUnit.MILLISECONDS)
        Thread { Thread.sleep(ms); note("Thread.sleep") }.start()
        val lock = Object()
        Thread { synchronized(lock) { lock.wait(ms) }; note("Object.wait") }.start()

        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        scope.launch { delay(ms); note("delay, main") }
        scope.launch(Dispatchers.Default) { delay(ms); note("delay, Default") }
        scope.launch(Dispatchers.IO) { delay(ms); note("delay, IO") }
        scope.launch { withTimeoutOrNull(ms) { awaitCancellation() }; note("withTimeout") }
        scope.launch { flow { emit(1); awaitCancellation() }.debounce(ms).first(); note("Flow.debounce") }

        ValueAnimator.ofFloat(0f, 1f).apply {
            duration = ms
            interpolator = LinearInterpolator()
            addListener(ended("ValueAnimator, end"))
            main.postDelayed({ note("ValueAnimator, half way", animatedFraction) }, ms / 2)
        }.start()
        ObjectAnimator.ofFloat(boxes[1], "translationX", 0f, 300f).apply { duration = ms; addListener(ended("ObjectAnimator, end")) }.start()
        boxes[2].animate().alpha(0.2f).setDuration(ms / 2).setStartDelay(ms / 2).withEndAction { note("View.animate, after a delay") }
        boxes[3].startAnimation(AlphaAnimation(1f, 0f).apply {
            duration = ms
            setAnimationListener(object : Animation.AnimationListener {
                override fun onAnimationStart(a: Animation) {}
                override fun onAnimationRepeat(a: Animation) {}
                override fun onAnimationEnd(a: Animation) = note("Animation, end")
            })
        })
        val first = System.nanoTime()
        Choreographer.getInstance().postFrameCallback(object : Choreographer.FrameCallback {
            override fun doFrame(now: Long) {
                if (now - first >= ms * 1_000_000) note("Choreographer") else Choreographer.getInstance().postFrameCallback(this)
            }
        })
        // The system keeps this one, in another process.
        getSystemService(AlarmManager::class.java)
            .setExact(AlarmManager.ELAPSED_REALTIME, SystemClock.elapsedRealtime() + ms, "case", { note("extra: AlarmManager") }, main)
        note("armed")
    }

    @androidx.compose.runtime.Composable
    private fun Composed(ms: Long) {
        var gone by remember { mutableStateOf(false) }
        val part by animateFloatAsState(if (gone) 1f else 0f, tween(ms.toInt(), easing = LinearEasing), label = "part") { note("Compose animateFloatAsState, end") }
        LaunchedEffect(Unit) { gone = true; delay(ms); note("Compose LaunchedEffect, delay") }
        LaunchedEffect(Unit) { delay(ms / 2); note("Compose animateFloatAsState, half way", part) }
        AnimatedVisibility(!gone, exit = fadeOut(tween(ms.toInt(), easing = LinearEasing))) {
            Text("Goes")
            DisposableEffect(Unit) { onDispose { note("Compose AnimatedVisibility, gone") } }
        }
        Text("$part")
        CircularProgressIndicator()
    }
}
