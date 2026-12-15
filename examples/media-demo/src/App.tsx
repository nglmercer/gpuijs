import { useEffect, useRef, useState } from "react"
import { Window } from "@gpuijs/core/react"
import { Chart, registerables } from "chart.js"

Chart.register(...registerables)

export function App() {
  return (
    <div className="page">
      <WindowCard />
      <CanvasCard />
      <VideoCard />
      <AudioCard />
    </div>
  )
}

// A 2D canvas drawn by hand every frame, and a Chart.js chart.
function CanvasCard() {
  const spinner = useRef<HTMLCanvasElement>(null)
  const chartCanvas = useRef<HTMLCanvasElement>(null)
  const chart = useRef<Chart | null>(null)

  useEffect(() => {
    const ctx = spinner.current!.getContext("2d")!
    let frame = 0
    const draw = (t: number) => {
      ctx.clearRect(0, 0, 200, 200)
      ctx.save()
      ctx.translate(100, 100)
      ctx.rotate(t / 600)
      const gradient = ctx.createLinearGradient(-60, 0, 60, 0)
      gradient.addColorStop(0, "#ff6b6b")
      gradient.addColorStop(1, "#4d96ff")
      ctx.fillStyle = gradient
      ctx.fillRect(-60, -20, 120, 40)
      ctx.restore()
      ctx.fillStyle = "#1f2328"
      ctx.font = "14px system-ui"
      ctx.fillText(`t = ${(t / 1000).toFixed(1)}s`, 10, 190)
      frame = requestAnimationFrame(draw)
    }
    frame = requestAnimationFrame(draw)
    return () => cancelAnimationFrame(frame)
  }, [])

  useEffect(() => {
    chart.current = new Chart(chartCanvas.current!, {
      type: "bar",
      data: { labels: ["Mon", "Tue", "Wed", "Thu", "Fri"], datasets: [{ label: "Visits", data: [12, 19, 7, 15, 10], backgroundColor: "#4d96ff" }] },
      options: { responsive: false },
    })
    return () => chart.current?.destroy()
  }, [])

  const shuffle = () => {
    const c = chart.current!
    c.data.datasets[0].data = c.data.labels!.map(() => Math.round(Math.random() * 20))
    c.update()
  }

  return (
    <section className="card">
      <h2>Canvas</h2>
      <div className="row">
        <canvas ref={spinner} width={200} height={200} />
        <div>
          <canvas ref={chartCanvas} className="chart" width={420} height={210} />
          <div className="bar">
            <button onClick={shuffle}>Shuffle data</button>
          </div>
        </div>
      </div>
    </section>
  )
}

function useLog() {
  const [log, setLog] = useState<string[]>([])
  return [log, (line: string) => setLog((l) => [line, ...l].slice(0, 6))] as const
}

// Native controls, plus the same element driven from JS, with the events it fires.
function VideoCard() {
  const video = useRef<HTMLVideoElement>(null)
  const [time, setTime] = useState(0)
  const [mounted, setMounted] = useState(true)
  const [log, add] = useLog()
  return (
    <section className="card">
      <h2>Video</h2>
      <div className="row">
        {mounted ? (
          <video
            ref={video}
            src="/clip.mp4"
            width={480}
            controls
            autoPlay
            muted
            loop
            onLoadedMetadata={(e) => add(`loadedmetadata ${e.currentTarget.duration.toFixed(2)}s ${e.currentTarget.videoWidth}×${e.currentTarget.videoHeight}`)}
            onPlay={() => add("play")}
            onPause={() => add("pause")}
            onSeeked={() => add("seeked")}
            onTimeUpdate={(e) => setTime(e.currentTarget.currentTime)}
          />
        ) : (
          <div className="video-unmounted">video unmounted</div>
        )}
        <div className="log">
          {log.map((l, i) => (
            <div key={i}>{l}</div>
          ))}
        </div>
      </div>
      <div className="bar">
        <button onClick={() => video.current!.play()}>play()</button>
        <button onClick={() => video.current!.pause()}>pause()</button>
        <button onClick={() => (video.current!.currentTime = 3)}>currentTime = 3</button>
        <button onClick={() => (video.current!.muted = !video.current!.muted)}>toggle muted</button>
        <button onClick={() => (video.current!.playbackRate = video.current!.playbackRate === 1 ? 2 : 1)}>1× / 2×</button>
        <button className="video-unmount" onClick={() => setMounted(false)}>unmount video</button>
        <button className="video-remount" onClick={() => setMounted(true)}>remount video</button>
        <span>{time.toFixed(2)}s</span>
      </div>
    </section>
  )
}

function WindowCard() {
  const nativeWindow = () => Window.getAllWindows()[0]
  return (
    <section className="card">
      <h2>Window</h2>
      <div className="bar">
        <button className="window-resize-small" onClick={() => nativeWindow()?.setSize(760, 560)}>resize 760×560</button>
        <button className="window-resize-large" onClick={() => nativeWindow()?.setSize(1100, 900)}>resize 1100×900</button>
        <button
          className="window-hide"
          onClick={() => {
            const win = nativeWindow()
            win?.hide()
            setTimeout(() => {
              win?.show()
              win?.focus()
            }, 4000)
          }}
        >
          hide briefly
        </button>
        <button
          className="window-restore-focus"
          onClick={() => {
            nativeWindow()?.restore()
            nativeWindow()?.focus()
          }}
        >
          restore + focus
        </button>
      </div>
    </section>
  )
}

// An <audio controls> bar, and a sound played with `new Audio()` outside the page.
function AudioCard() {
  const tone = useRef<HTMLAudioElement>(null)
  const [time, setTime] = useState(0)
  const [playing, setPlaying] = useState(false)
  const [log, add] = useLog()
  const beep = () => {
    const a = new Audio("/beep.wav")
    a.addEventListener("ended", () => add("beep ended"))
    a.play()
  }
  // Removing a playing element pauses it, as in a browser: the host releases its decoders.
  const removeWhilePlaying = () => {
    const a = document.createElement("audio")
    a.src = "/tone.m4a"
    a.addEventListener("play", () => add("remove-probe play"))
    a.addEventListener("pause", () => add("remove-probe paused"))
    document.body.appendChild(a)
    a.play()
    setTimeout(() => a.remove(), 1200)
  }
  // Removing an already-paused element must still release its decoder and output.
  const removeWhilePaused = () => {
    const a = document.createElement("audio")
    a.src = "/tone.m4a"
    document.body.appendChild(a)
    a.play()
    setTimeout(() => {
      a.pause()
      setTimeout(() => {
        a.remove()
        add("paused-remove done")
      }, 300)
    }, 900)
  }
  // The stalled-source probe of #109: play() must stay pending and `playing` must not
  // fire while the source never answers; the terminal error rejects the promise.
  const stallPlay = () => {
    const a = new Audio("http://127.0.0.1:4175/stall.wav")
    const start = Date.now()
    const log2 = (event: string) => add(`stall ${Date.now() - start}ms ${event}`)
    for (const name of ["play", "playing", "loadedmetadata", "error"]) {
      a.addEventListener(name, () => log2(name))
    }
    a.play().then(() => log2("resolved"), () => log2("rejected"))
  }
  // The remove-and-seek race: the pause report must not clobber the newer currentTime.
  const removeAndSeek = () => {
    const a = document.createElement("audio")
    a.src = "/tone.m4a"
    document.body.appendChild(a)
    a.play()
    setTimeout(() => {
      a.remove()
      a.currentTime = 3
      setTimeout(() => add("remove-seek time " + a.currentTime.toFixed(1)), 700)
    }, 1200)
  }
  return (
    <section className="card">
      <h2>Audio</h2>
      <audio
        ref={tone}
        src="/tone.m4a"
        controls
        onPlay={() => { setPlaying(true); add("tone play") }}
        onPause={() => { setPlaying(false); add("tone pause") }}
        onEnded={() => { setPlaying(false); add("tone ended") }}
        onTimeUpdate={(e) => setTime(e.currentTarget.currentTime)}
      />
      <div className="bar">
        <button onClick={beep}>new Audio("/beep.wav").play()</button>
        <button className="tone-play" onClick={() => tone.current!.play()}>tone.play()</button>
        <button className="tone-pause" onClick={() => tone.current!.pause()}>tone.pause()</button>
        <button className="tone-seek" onClick={() => (tone.current!.currentTime = 0.2)}>tone.currentTime = 0.2</button>
        <button className="stall-play" onClick={stallPlay}>stalled source play()</button>
        <button className="remove-while-playing" onClick={removeWhilePlaying}>remove while playing</button>
        <button className="remove-and-seek" onClick={removeAndSeek}>remove and seek</button>
        <button className="remove-while-paused" onClick={removeWhilePaused}>remove while paused</button>
        <div className={`audio-state ${playing ? "on" : "off"}`}>{time.toFixed(2)}s</div>
      </div>
      <div className="log">
        {log.map((l, i) => (
          <div key={i}>{l}</div>
        ))}
      </div>
    </section>
  )
}
